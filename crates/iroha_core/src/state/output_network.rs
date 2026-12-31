//! Actual Network execution and rejection settlement under one retained budget.
//!
//! Exact source routes and global carrier validation time are frozen before any
//! source runs. The caller still owes complete proposal/finality, duplicate/replay,
//! control, host-memory and common-wire admission before production integration.
//! Every global input, including the verified merged suffix, shares this executor.
//! Its original source and captured execution route survive rejection and fee handling.

use super::*;
use crate::fastpq::PreparedTransferDigests;
use crate::state::StateReadOnly;
use crate::{
    queue::RoutingDecision,
    smartcontracts::ivm::cache::IvmCache,
    state::contract_event_journal::DrainedContractEvents,
    state::network_policy_routes::CapturedNetworkPolicyRoute,
    sumeragi::lanes::routing::{RootScopeReadScope, with_reused_root_scope_reads},
    tx::{
        AdmittedEntrypoint, execution_attempt_from_admission_failure,
        rejected_transaction_gas_is_accountable,
    },
};
use iroha_data_model::{
    ValidationFail,
    block::execution_output::{ExecutionOutputC10V1, ExecutionSourceC10V1},
    events::{EventBox, trigger_completed::TriggerCompletedEvent},
    transaction::{SignedTransaction, TransactionResult, error::TransactionRejectionReason},
};

#[path = "output_payment_run.rs"]
mod payment_run;
use payment_run::PaymentObservation;
pub(super) use payment_run::RepeatablePayments;
#[cfg(test)]
pub(crate) use payment_run::payments_in_runs;
#[cfg(test)]
pub(super) use payment_run::probe as payment_run_probe;

#[path = "output_network_axt.rs"]
mod axt;

impl StateBlock<'_> {
    pub(super) fn axt_source_receipts_selected(&self) -> Result<bool, &'static str> {
        let current = self.world.runtime_selection.get();
        if !crate::runtime::keyed_state::selected(current) {
            return Ok(false);
        }
        iroha_data_model::runtime::axt_source_receipts::selected(
            current,
            &crate::runtime::change_set::PublishedDefinitions(&self.world.runtime_definitions),
        )
    }
}

struct FrozenNetworkSource<'source> {
    pub(super) routing: RoutingDecision,
    admission: Option<
        Result<AdmittedEntrypoint<'source>, ExecutionAttemptError<TransactionRejectionReason>>,
    >,
    quarantine: QuarantineAdmission,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuarantineAdmission {
    Normal,
    Selected,
    Overflow,
}

struct FrozenQuarantinePolicy {
    max_sources: usize,
    max_gas: u64,
}

pub(super) struct FrozenNetworkSources<'source> {
    sources: Vec<FrozenNetworkSource<'source>>,
    // One authenticated capability per original ordinal at genesis only.
    // Successor blocks never carry a header and two hashes in every slot.
    genesis: Option<Vec<crate::block::AuthenticatedGenesisTransaction>>,
    pub(super) order: Option<Vec<usize>>,
    quarantine_policy: FrozenQuarantinePolicy,
}

// At least two independent admission chunks. Below this, a scoped job
// cannot split the work with the current minimum Rayon grain.
const ADMISSION_GRAIN: usize = 32;
const PARALLEL_INPUTS: usize = 2 * ADMISSION_GRAIN;

/// Both schedules split the digest work at an existing execution boundary.
struct ExecutionRuns {
    /// Initial inputs executed one at a time.
    prefix: usize,
    /// End of the numeric windows that can overlap a pending digest suffix.
    ordinary_lead: usize,
    /// Whether the sampled terms justify funding payment observation.
    repeated: bool,
}

impl ExecutionRuns {
    /// A payment run needs the entire suffix immediately after observation.
    fn lead(&self) -> usize {
        if self.repeated {
            self.prefix
        } else {
            self.ordinary_lead
        }
    }
}

/// Choose the split using only the original source positions and signed terms.
/// Gated external inputs are already in original order. Execution independently
/// checks its frozen order and can still decline to fund observation.
fn execution_runs<'a>(
    count: usize,
    order: Option<&[usize]>,
    unmetered: bool,
    inputs: impl Iterator<Item = Option<&'a SignedTransaction>>,
) -> ExecutionRuns {
    use crate::state::fastpq_quantity_capture::ordered::WINDOW;

    if count < 8 || order.is_some_and(|order| !order.iter().copied().eq(0..count)) {
        return ExecutionRuns {
            prefix: count,
            ordinary_lead: count,
            repeated: false,
        };
    }
    let prefix = (count / 2).min(PreparedTransferDigests::OBSERVATION_PREFIX);
    let ordinary_lead = if count >= PARALLEL_INPUTS && unmetered {
        prefix + (count / (6 * WINDOW)) * WINDOW
    } else {
        count
    };
    ExecutionRuns {
        prefix,
        ordinary_lead,
        repeated: unmetered && payment_run::repeated_payments(count, prefix, inputs),
    }
}

impl PreparedTransferDigests {
    /// Only the unmetered, complete external sequence is eligible for staging.
    pub(crate) fn staged_lead<'a>(
        count: usize,
        inputs: impl Iterator<Item = Option<&'a SignedTransaction>>,
    ) -> usize {
        execution_runs(count, None, true, inputs).lead()
    }

    /// Exercise the frozen-order decision without applying the payment block.
    #[cfg(test)]
    pub(crate) fn frozen_lead_for_test<'a>(
        order: &[usize],
        inputs: impl Iterator<Item = &'a SignedTransaction>,
    ) -> usize {
        execution_runs(order.len(), Some(order), true, inputs.map(Some)).lead()
    }
}

impl StateBlock<'_> {
    /// Keep the admitted proposal's private scratch on its one execution
    /// owner. A refusal before Network drops it with that owner. Lookup
    /// remains disabled until the frozen inputs match in the ordered loop.
    pub(crate) fn stage_payment_digests(&mut self, staged: PreparedTransferDigests) {
        self.prepared_transfer_digests = staged;
    }
}

impl<'source> ExecutionOutputProducer<'_, '_, 'source> {
    /// Resolve actual Network sources once, preserving immutable output positions.
    pub(super) fn execute_network_sources(
        &mut self,
        genesis: Option<&crate::block::AuthenticatedGenesisOutputSource>,
    ) -> Result<(), ExecutionAttemptError<String>> {
        let result = (|| {
            if self.failed
                || self.network_sources.is_some()
                || self.network_resolved.iter().any(|done| *done)
            {
                return Err("Network execution is repeated or has already started".into());
            }
            let receipts = self.state.take_network_signatures();
            let sources = self.freeze_network_sources(genesis, receipts)?;
            if !self.source_entries.is_empty()
                || !self.source_routes.is_empty()
                || sources.sources.len() > self.source_entries.capacity()
                || sources.sources.len() > self.source_routes.capacity()
            {
                return Err("Network source storage differs from its retained plan".into());
            }
            // Existing bounded backing retains canonical source order even if
            // execution visits a reveal out of that order. No second map exists.
            for (index, frozen) in sources.sources.iter().enumerate() {
                let input = self
                    .source
                    .network_entrypoint_at(index)
                    .ok_or("Network source lost its exact original input")?;
                self.source_entries.push(OwnedExecutionSource::new(
                    Hash::from(input.execution_call_hash()),
                    Some(frozen.routing.lane_id),
                    frozen.routing.dataspace_id,
                ));
                self.source_routes.push(frozen.routing);
            }
            self.network_sources = Some(sources);
            let order = self
                .network_sources
                .as_mut()
                .and_then(|plan| plan.order.take())
                .ok_or("Network execution order lost its owner")?;
            let mut cache = IvmCache::with_prepared_contract_cache(
                self.state.pipeline.cache_size,
                self.state.pipeline_ivm_prepared_cache.clone(),
            );
            // Genesis can replace the handshake parameter. Each genesis source must
            // release its original metadata custody before the next source runs.
            if genesis.is_some() {
                for index in order {
                    self.execute_network_source(index, &mut cache)?;
                }
                Ok(())
            } else {
                let result =
                    with_reused_root_scope_reads(RootScopeReadScope::NetworkExecution, || {
                        self.execute_ordered_network(&order, &mut cache)
                    });
                self.state.fastpq_quantity_candidate.clear_window();
                result
            }
        })();
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    /// Keep the original State transaction and admission boundary for each input.
    /// A short prefix supplies applied facts to the numeric executor. Reveal
    /// reordering or an unsupported row never changes the frozen execution order.
    fn execute_ordered_network(
        &mut self,
        order: &[usize],
        cache: &mut IvmCache,
    ) -> Result<(), ExecutionAttemptError<String>> {
        self.state
            .fastpq_quantity_candidate
            .plan_network(order.len());
        let mut runs = execution_runs(
            order.len(),
            Some(order),
            norito::core::unmetered_encode_root(),
            self.source.network_entrypoints().map(|input| match input {
                TransactionEntrypoint::External(signed) => Some(signed),
                _ => None,
            }),
        );
        let prefix = runs.prefix;
        self.payments = None;
        if runs.repeated {
            runs.repeated = self.fund_payment_observation(order.len());
        }
        let lead = runs.lead();
        let pool = self.state.state_ref.pipeline_parallelism().pool();
        let sources = self
            .network_sources
            .as_ref()
            .ok_or("missing frozen sources")?;
        let eligible = |frozen: &FrozenNetworkSource<'_>| {
            frozen.quarantine == QuarantineAdmission::Normal
                && frozen.admission.as_ref().is_some_and(Result::is_ok)
        };
        let staged = std::mem::take(&mut self.state.prepared_transfer_digests);
        let (plan, pending) = staged
            .resume(pool.as_deref(), lead, order.len(), |index| {
                if !eligible(sources.sources.get(index)?) {
                    return None;
                }
                Some(self.source_entries.get(index)?.call())
            })
            .map_or_else(
                || {
                    let candidates = self
                        .source
                        .network_entrypoints()
                        .zip(&self.source_entries)
                        .zip(&sources.sources)
                        .filter_map(|((input, entry), frozen)| {
                            if !eligible(frozen) {
                                return None;
                            }
                            Some((entry.call(), signed_source(input)?))
                        });
                    PreparedTransferDigests::start_signed(candidates, pool.as_deref(), lead)
                },
                |plan| (plan, None),
            );
        // An external pool.install for the lead's numeric commitments can sit
        // behind the entire digest suffix. Keep those few windows on State
        // while the pool owns that suffix. The live checks and either scan
        // pass are identical, including when packing produced no second run.
        let lead_pool = if pending.is_none() && !plan.hashing() {
            pool.as_deref()
        } else {
            None
        };
        self.state.prepared_transfer_digests = plan;
        let mut execute = |this: &mut Self| {
            for &index in &order[..prefix] {
                this.execute_network_source(index, cache)?;
            }
            this.execute_payment_windows(&order[prefix..lead], cache, lead_pool)
        };
        if let Some(pending) = pending {
            let (result, completed) = pending
                .finish_during(pool.as_deref().expect("parallel payment pool"), || {
                    execute(self)
                });
            result?;
            completed.install(&mut self.state.prepared_transfer_digests);
        } else {
            // A refusal here leaves a staged suffix with the State overlay,
            // whose retirement cancels it.
            execute(self)?;
            self.state.prepared_transfer_digests.join();
        }
        self.execute_payment_windows(&order[lead..], cache, pool.as_deref())
    }

    fn execute_payment_windows(
        &mut self,
        order: &[usize],
        cache: &mut IvmCache,
        pool: Option<&rayon::ThreadPool>,
    ) -> Result<(), ExecutionAttemptError<String>> {
        use crate::state::fastpq_quantity_capture::ordered::{Pass, WINDOW, next_chunk};
        let mut rest = order;
        // Whatever ends a run goes to the ordinary executor in the same order.
        // Its share starts small and doubles, so inputs that never form a run
        // cost a logarithmic number of attempts and keep their full windows.
        let mut ordinary = if self.observes_payments() {
            payment_run::MIN_RUN
        } else {
            WINDOW
        };
        while !rest.is_empty() {
            let done = self.execute_payment_run(rest, pool, cache)?;
            if done != 0 {
                rest = &rest[done..];
                ordinary = payment_run::MIN_RUN;
                continue;
            }
            // A run stops where an evidence table is full. One ordinary
            // payment beyond that point grows it as it always would.
            let share = match self.payment_run_room() {
                Some(room) if room < payment_run::MIN_RUN => room + 1,
                _ => {
                    let share = ordinary;
                    ordinary = next_chunk(ordinary);
                    share
                }
            };
            let (chunk, later) = rest.split_at(rest.len().min(share));
            if let Some(offset) = self.execute_payment_pass(chunk, Pass::Initial, pool, cache)? {
                self.execute_payment_pass(&chunk[offset..], Pass::Resume, pool, cache)?;
            }
            rest = later;
        }
        Ok(())
    }

    /// Execute each input once, on the caller. No worker may inspect the
    /// ordered overlay or determine whether the next input can execute.
    fn execute_payment_pass(
        &mut self,
        chunk: &[usize],
        pass: crate::state::fastpq_quantity_capture::ordered::Pass,
        pool: Option<&rayon::ThreadPool>,
        cache: &mut IvmCache,
    ) -> Result<Option<usize>, ExecutionAttemptError<String>> {
        let plan = self.plan_ordered_window(chunk, pass, pool)?;
        let run = &chunk[..plan.resume.unwrap_or(chunk.len())];
        let mut execute = |indices: &[usize]| {
            indices
                .iter()
                .try_for_each(|&index| -> Result<(), ExecutionAttemptError<String>> {
                    self.execute_network_source(index, cache)?;
                    #[cfg(test)]
                    payment_run::probe::hold_after(
                        index,
                        self.state.pipeline_ivm_prepared_cache.execution_budget(),
                    );
                    Ok(())
                })
        };
        if let Some(pending) = plan.pending {
            let (result, ready) =
                pending.finish_during(|lead| execute(&run[..lead]).map(|()| &run[lead..]));
            let tail = result?;
            ready.install(&mut self.state.fastpq_quantity_candidate);
            for &index in tail {
                self.execute_network_source(index, cache)?;
                #[cfg(test)]
                payment_run::probe::hold_after(
                    index,
                    self.state.pipeline_ivm_prepared_cache.execution_budget(),
                );
            }
        } else {
            execute(run)?;
        }
        Ok(plan.resume)
    }

    fn plan_ordered_window<'pool>(
        &mut self,
        chunk: &[usize],
        pass: crate::state::fastpq_quantity_capture::ordered::Pass,
        pool: Option<&'pool rayon::ThreadPool>,
    ) -> Result<
        crate::state::fastpq_quantity_capture::ordered::PlannedWindow<'pool>,
        ExecutionAttemptError<String>,
    > {
        let start = chunk[0];
        let frozen = &self
            .network_sources
            .as_ref()
            .ok_or("Network execution has no frozen admission")?
            .sources;
        let entries = &self.source_entries;
        let source = &self.source;
        let inputs = chunk.iter().map(|&index| {
            let row = frozen.get(index)?;
            if row.quarantine != QuarantineAdmission::Normal || !row.admission.as_ref()?.is_ok() {
                return None;
            }
            let TransactionEntrypoint::External(signed) = source.network_entrypoint_at(index)?
            else {
                return None;
            };
            Some((signed, entries.get(index)?))
        });
        Ok(self
            .state
            .plan_payment_window(start, &entries[..start], inputs, chunk.len(), pass, pool)
            .unwrap_or_default())
    }

    /// Recheck ordinary envelopes against the actual block-start parameters.
    /// Workers borrow no State and write only the final slot for their ordinal.
    /// A worker with a codec scope leaves its slot for the caller. A deferred
    /// check is never retried here or projected into a rejection.
    fn prepare_network_admission(
        &self,
        receipts: &[crate::block::valid::VerifiedSignature],
        slots: &mut Vec<FrozenNetworkSource<'source>>,
    ) {
        use iroha_data_model::account::address::{ChainDiscriminantGuard, chain_discriminant};
        use rayon::prelude::*;

        let source = self.source.block();
        let inputs = source.external_entrypoints_slice();
        if inputs.len() < PARALLEL_INPUTS
            || receipts.len() != inputs.len()
            || !norito::core::unmetered_encode_root()
            || !inputs.iter().all(|input| matches!(
                input, TransactionEntrypoint::External(tx)
                if tx.attachments().is_none() && tx.metadata().is_empty()
                    && matches!(tx.instructions(), iroha_data_model::transaction::Executable::Instructions(_))
            ))
        {
            return;
        }
        let Some(pool) = self
            .state
            .state_ref
            .pipeline_parallelism()
            .pool()
            .filter(|pool| pool.current_num_threads() > 1)
        else {
            return;
        };
        let Ok(policy) = self.state.crypto_admission_policy() else {
            return;
        };
        let network = &self.state.network_id;
        let parameters = self.state.world.parameters.get();
        let drift = parameters.sumeragi().max_clock_drift();
        let limits = parameters.transaction();
        let time = source.header().creation_time();
        let profile = chain_discriminant();
        let isolate = crate::status::replay_observations_are_isolated();
        // Reuse the allocation made before any validation. No second collection
        // of transactions or verdicts is retained. Routing is installed below
        // by the serial owner before any slot can be published.
        pool.install(|| {
            inputs
                .par_iter()
                .zip_eq(receipts.par_iter())
                .with_min_len(ADMISSION_GRAIN)
                .map(|(input, receipt)| {
                    let _observations = isolate.then(crate::status::isolate_replay_observations);
                    let _profile = ChainDiscriminantGuard::enter(profile);
                    let admission = norito::core::unmetered_encode_root().then(|| {
                        AdmittedEntrypoint::validate(
                            input,
                            network,
                            drift,
                            limits,
                            policy,
                            time,
                            Some(*receipt),
                        )
                        .map_err(execution_attempt_from_admission_failure)
                    });
                    FrozenNetworkSource {
                        routing: RoutingDecision::default(),
                        admission,
                        quarantine: QuarantineAdmission::Normal,
                    }
                })
                .collect_into_vec(slots);
        });
    }

    fn freeze_network_sources(
        &self,
        genesis: Option<&crate::block::AuthenticatedGenesisOutputSource>,
        receipts: Vec<crate::block::valid::VerifiedSignature>,
    ) -> Result<FrozenNetworkSources<'source>, ExecutionAttemptError<String>> {
        let source = self.source.block();
        let genesis_account = match (source.header().is_genesis(), genesis) {
            (true, Some(genesis)) if self.state.block_hashes.is_empty() => {
                Some(genesis.account_for(source)?)
            }
            (false, None) => None,
            _ => return Err("Network source lacks its exact initial genesis admission".into()),
        };
        let now = source.header().creation_time();
        let count = source.network_entrypoint_count();
        let policy_routes = self
            .state
            .network_policy_routes
            .as_ref()
            .ok_or("Network source lacks its original pre-effect physical policy owner")?;
        policy_routes.validate_carrier(source)?;
        let parameters = self.state.world.parameters.get();
        let mut sources = Vec::new();
        sources.try_reserve_exact(count).map_err(|_| {
            ExecutionAttemptError::Deferred(
                ivm::error::ExecutionDeferral::AllocationUnavailable.into(),
            )
        })?;
        let mut bootstrap = if let Some(authority) = genesis {
            let mut entries = Vec::new();
            entries.try_reserve_exact(count).map_err(|_| {
                ExecutionAttemptError::Deferred(
                    ivm::error::ExecutionDeferral::AllocationUnavailable.into(),
                )
            })?;
            Some((authority, entries))
        } else {
            self.prepare_network_admission(&receipts, &mut sources);
            None
        };
        let mut receipts = receipts.into_iter();
        for (index, input) in source.network_entrypoints().enumerate() {
            let (routing, policy_route) = policy_routes.get(source, index)?;
            // Lane admission does not preserve TTL. Expansion filters invalid
            // merged inputs at this same global time before they enter Network,
            // and execution repeats normal network/expiry validation. It verifies
            // each input's signature again unless static validation of this block
            // left a receipt for that input's exact signed envelope.
            let validation_time = now;
            let receipt = signed_source(input).and_then(|_| receipts.next());
            let admission = if let Some(prepared) = sources
                .get_mut(index)
                .and_then(|slot| slot.admission.take())
            {
                prepared
            } else if let Some(account) = genesis_account {
                AdmittedEntrypoint::validate_genesis(
                    input,
                    parameters.sumeragi().max_clock_drift(),
                    account,
                    validation_time,
                )
                .ok_or("authenticated genesis contains a non-signed Network source")?
                .map_err(execution_attempt_from_admission_failure)
            } else {
                AdmittedEntrypoint::validate(
                    input,
                    &self.state.network_id,
                    parameters.sumeragi().max_clock_drift(),
                    parameters.transaction(),
                    self.state.crypto_admission_policy().map_err(|_| {
                        ExecutionAttemptError::Deferred(
                            ivm::error::ExecutionDeferral::LocalInvariantViolation.into(),
                        )
                    })?,
                    validation_time,
                    receipt,
                )
                .map_err(execution_attempt_from_admission_failure)
            };
            // A local refusal has no transaction verdict and must leave before
            // time/fraud filtering can replace it or any Network row can be stored.
            let admission = match admission {
                Ok(accepted) => Ok(accepted),
                Err(ExecutionAttemptError::Rejected(completed)) => Err(completed),
                Err(ExecutionAttemptError::Deferred(original)) => {
                    return Err(ExecutionAttemptError::Deferred(original));
                }
            };
            let admission = if genesis_account.is_none() {
                if let Some(signed) = signed_source(input) {
                    if signed.creation_time() >= now {
                        Err(TransactionRejectionReason::Validation(
                            ValidationFail::NotPermitted(format!(
                                "transaction creation time {} is not earlier than block creation time {}",
                                signed.creation_time().as_millis(),
                                now.as_millis(),
                            )),
                        ))
                    } else {
                        #[cfg(feature = "telemetry")]
                        let telemetry = Some(self.state.telemetry);
                        #[cfg(not(feature = "telemetry"))]
                        let telemetry = None;
                        let fraud = policy_route.physical().map_or_else(
                            || Ok(()),
                            |physical| {
                                let physical = physical.decision();
                                crate::tx::enforce_fraud_policy(
                                    &self.state.fraud_monitoring,
                                    signed.metadata(),
                                    telemetry,
                                    &crate::tx::LaneAssignment {
                                        lane_id: physical.lane_id,
                                        dataspace_id: physical.dataspace_id,
                                        dataspace_catalog: &self.state.nexus.dataspace_catalog,
                                    },
                                )
                            },
                        );
                        match fraud {
                            Ok(()) => admission,
                            Err(ExecutionAttemptError::Rejected(completed)) => Err(completed),
                            Err(ExecutionAttemptError::Deferred(original)) => {
                                return Err(ExecutionAttemptError::Deferred(original));
                            }
                        }
                    }
                } else {
                    admission
                }
            } else {
                admission
            };
            if let Some((authority, entries)) = &mut bootstrap {
                entries.push(authority.transaction_for(source, index)?);
            }
            let frozen = FrozenNetworkSource {
                routing,
                admission: Some(admission.map_err(ExecutionAttemptError::Rejected)),
                quarantine: QuarantineAdmission::Normal,
            };
            if let Some(slot) = sources.get_mut(index) {
                *slot = frozen;
            } else {
                sources.push(frozen);
            }
        }
        self.freeze_network_order(sources, bootstrap.map(|(_, entries)| entries))
    }

    /// Both source kinds share frozen reveal order and no-refill quarantine
    /// ranking. Later State changes cannot change selection or reorder effects.
    fn freeze_network_order(
        &self,
        mut sources: Vec<FrozenNetworkSource<'source>>,
        genesis: Option<Vec<crate::block::AuthenticatedGenesisTransaction>>,
    ) -> Result<FrozenNetworkSources<'source>, ExecutionAttemptError<String>> {
        let count = self.source.network_entrypoint_count();
        if sources.len() != count
            || genesis.is_some() != self.source.header().is_genesis()
            || genesis
                .as_ref()
                .is_some_and(|entries| entries.len() != count)
        {
            return Err("Network admission lost a source position".into());
        }
        let quarantine_policy = FrozenQuarantinePolicy {
            max_sources: self.state.pipeline.quarantine_max_txs_per_block,
            max_gas: self.state.pipeline.quarantine_tx_max_gas,
        };
        let mut order = Vec::new();
        let mut reveal_positions = Vec::new();
        let mut sorted_reveals = Vec::new();
        let mut quarantine_candidates = Vec::new();
        for vector in [&mut order, &mut reveal_positions] {
            vector.try_reserve_exact(count).map_err(|_| {
                ExecutionAttemptError::Deferred(
                    ivm::error::ExecutionDeferral::AllocationUnavailable.into(),
                )
            })?;
        }
        sorted_reveals.try_reserve_exact(count).map_err(|_| {
            ExecutionAttemptError::Deferred(
                ivm::error::ExecutionDeferral::AllocationUnavailable.into(),
            )
        })?;
        quarantine_candidates
            .try_reserve_exact(count)
            .map_err(|_| {
                ExecutionAttemptError::Deferred(
                    ivm::error::ExecutionDeferral::AllocationUnavailable.into(),
                )
            })?;
        for (index, frozen) in sources.iter_mut().enumerate() {
            let input = self
                .source
                .network_entrypoint_at(index)
                .ok_or("Network ordering lost a source")?;
            if frozen.admission.as_ref().is_some_and(Result::is_ok)
                && signed_source(input).is_some_and(crate::tx::is_quarantine_transaction)
            {
                quarantine_candidates.push((input.hash(), index));
                frozen.quarantine = QuarantineAdmission::Overflow;
            }
            order.push(index);
            if let TransactionEntrypoint::SealedReveal(reveal) = input {
                reveal_positions.push(index);
                sorted_reveals.push((
                    crate::tx::sealed_reveal_execution_key(self.state, reveal)
                        .map_err(ExecutionAttemptError::Deferred)?,
                    index,
                ));
            }
        }
        sorted_reveals.sort_unstable();
        for (slot, (_, source)) in reveal_positions.into_iter().zip(sorted_reveals) {
            order[slot] = source;
        }
        quarantine_candidates.sort_unstable();
        for (_, index) in quarantine_candidates
            .into_iter()
            .take(quarantine_policy.max_sources)
        {
            sources[index].quarantine = QuarantineAdmission::Selected;
        }
        Ok(FrozenNetworkSources {
            sources,
            genesis,
            order: Some(order),
            quarantine_policy,
        })
    }

    /// A later Pipeline phase consumes this frozen route, never reroutes against
    /// State changed by an earlier Network source.
    pub(super) fn network_route(&self, index: usize) -> Option<RoutingDecision> {
        self.network_sources
            .as_ref()?
            .sources
            .get(index)
            .map(|source| source.routing)
    }

    pub(super) fn execute_network_source(
        &mut self,
        index: usize,
        cache: &mut IvmCache,
    ) -> Result<(), ExecutionAttemptError<String>> {
        let policy = &self
            .network_sources
            .as_ref()
            .ok_or("Network execution has no frozen quarantine policy")?
            .quarantine_policy;
        if policy.max_sources != self.state.pipeline.quarantine_max_txs_per_block
            || policy.max_gas != self.state.pipeline.quarantine_tx_max_gas
        {
            return Err("Network quarantine policy changed after source admission".into());
        }
        let input_index = u32::try_from(index).map_err(|_| "Network position exceeds u32")?;
        let slot = NetworkRowSlot::prepare(&mut self.rows, &mut self.network_resolved, index)?;
        let input = self
            .source
            .network_entrypoint_at(index)
            .ok_or("Network source disappeared")?;
        let plan = self
            .network_sources
            .as_mut()
            .ok_or("Network admission has no frozen plan")?;
        let frozen = plan
            .sources
            .get_mut(index)
            .ok_or("Network admission has no frozen source")?;
        let genesis = plan
            .genesis
            .as_ref()
            .map(|entries| {
                entries
                    .get(index)
                    .ok_or("missing authenticated genesis source")
            })
            .transpose()?;
        let routing = frozen.routing;
        let admitted = frozen
            .admission
            .take()
            .ok_or("Network admission was consumed twice")?;
        let admitted = match admitted {
            Ok(accepted) => Ok(accepted),
            Err(ExecutionAttemptError::Rejected(completed)) => Err(completed),
            Err(ExecutionAttemptError::Deferred(original)) => {
                return Err(ExecutionAttemptError::Deferred(original));
            }
        };
        let quarantine = frozen.quarantine;
        let reservation = self
            .budget
            .as_mut()
            .ok_or("output budget already consumed")?
            .begin(lifecycle::empty(
                ExecutionOutputV1::network_output_limit_rejection(input_index),
                self.lifecycle,
            ))?;
        let (captured_native, policy_route) = self
            .state
            .network_policy_routes
            .as_ref()
            .ok_or("Network source lost its physical policy owner")?
            .get(self.source.block(), index)?;
        if captured_native != routing {
            return Err("Network source changed its captured native route".into());
        }
        let receipt = if admitted.is_ok() && quarantine != QuarantineAdmission::Overflow {
            axt::SourceReceipt::begin(self.state, input_index, input, genesis)?
        } else {
            None
        };
        let mut custody;
        let row;
        let mut observed = self.payments.is_some().then(PaymentObservation::default);
        (row, custody) = execute_network_attempt_with_amx(
            self.state,
            &self.source,
            input,
            input_index,
            u64::from(input_index),
            self.source.header().height().get(),
            routing,
            &(policy_route),
            admitted,
            genesis,
            quarantine == QuarantineAdmission::Overflow,
            reservation,
            cache,
            self.amx_legs.as_deref_mut(),
            observed.as_mut(),
        )?;
        if let Some(receipt) = receipt
            && row.result().is_ok()
        {
            receipt.record(self.state, &row)?;
        }
        if let (Some(payments), Some(observed)) = (&mut self.payments, observed) {
            payments.observe(input, observed);
        }
        if custody.is_some() {
            let destination = self
                .lifecycle_custody
                .as_mut()
                .ok_or("lifecycle output lost its custody owner")?;
            if destination.as_slice().len() == destination.capacity() {
                return Err("lifecycle custody row capacity exhausted".into());
            }
            destination.push_reserved(custody.take().expect("checked custody presence"));
        }
        slot.retain(row);
        Ok(())
    }
}

/// Equality of one borrowed Network input with its projection.
///
/// The same reference is trivially equal; only distinct values pay the
/// structural comparison, which encodes every instruction on both sides.
fn same_entrypoint(known: &TransactionEntrypoint, input: &TransactionEntrypoint) -> bool {
    core::ptr::eq(known, input) || known == input
}
/// Execute one authenticated source under the shared State/witness/output owner.
/// The caller owns the complete authenticated input projection and frozen route;
/// this function never derives invocation authority from a supplied hash.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(super) fn execute_network_attempt_with_amx<'attempt>(
    state: &'attempt mut StateBlock<'_>,
    inputs: &(impl iroha_data_model::block::execution_output::ExecutionInputs + ?Sized),
    input: &'attempt TransactionEntrypoint,
    input_index: u32,
    execution_index: u64,
    height: u64,
    routing: RoutingDecision,
    policy_route: &CapturedNetworkPolicyRoute,
    admitted: Result<AdmittedEntrypoint<'_>, TransactionRejectionReason>,
    genesis: Option<&crate::block::AuthenticatedGenesisTransaction>,
    quarantine_overflow: bool,
    mut reservation: iroha_data_model::block::output_budget::ExecutionOutputReservation<'_>,
    cache: &mut IvmCache,
    amx_legs: Option<&'attempt mut crate::sumeragi::amx::NativeAmxLegPreparations>,
    observation: Option<&mut PaymentObservation>,
) -> Result<(ExecutionOutputV1, Option<lifecycle::Ledger>), ExecutionAttemptError<String>> {
    if !inputs
        .input_at(input_index as usize)
        .is_some_and(|known| same_entrypoint(known, input))
        || state._curr_block.height().get() != height
        || admitted
            .as_ref()
            .is_ok_and(|accepted| !same_entrypoint(accepted.entrypoint(), input))
    {
        return Err("Network attempt differs from its exact authenticated projection".into());
    }
    // A signerless ballot is decided against the board World keeps for its scope, and boards
    // exist only where this block's governance pass ran Parliament's items: on the global
    // chain's ordinary carrier of a root whose selection installs the anonymous family
    // (`specs/parliament_private_ballot_design.md` §3.6, §12.3 slice 4). Every other block
    // that carries one is invalid, exactly as on a release without the family.
    let ballot = match input {
        TransactionEntrypoint::AnonymousBallot(envelope) => Some(envelope),
        TransactionEntrypoint::External(_)
        | TransactionEntrypoint::SealedCommitment(_)
        | TransactionEntrypoint::SealedReveal(_) => None,
    };
    // SPEC: §13.4 HC815 — only a block whose pass ran Parliament's items executes ballots.
    if ballot.is_some()
        && !state.parliament_pass_ran()
        && !cfg!(all(test, sumeragi_core_mutation = "HC815"))
    {
        return Err(
            "an anonymous ballot input needs a block whose governance pass ran Parliament's items"
                .into(),
        );
    }
    // R-EX is a property of the original signed source and original parent state.
    // Admission is only a precheck; an eligible forgery cannot become an ordinary
    // rejected output (and a free failed transaction) inside a valid block.
    let requires_forgery_success =
        crate::smartcontracts::isi::sccp::admission::exempt_class_of_entrypoint_from(
            &crate::smartcontracts::isi::sccp::eligibility::BlockParent(&state.world),
            input,
            crate::smartcontracts::isi::sccp::hold::committed_time_ms(state)
                .map_err(|error| error.to_string())?,
            |_| Ok(state.governance_due_applied()),
        ) == Some(crate::smartcontracts::isi::sccp::admission::SccpExemptClassV1::ForgeryEvidence);
    let requires_keepalive_success = crate::smartcontracts::isi::sccp::keepalive::payload(input)
        .is_some_and(|payload| {
            crate::smartcontracts::isi::sccp::keepalive::count(&payload.instructions) != 0
        });
    state.retain_fastpq_source_invocation(Hash::from(input.execution_call_hash()))?;
    let gas_before = state.gas_used_in_block;
    let gas_limit = state.gas_limit_per_block;
    let lifecycle_enabled = state.lifecycle_output_enabled()?;
    let maximum = state.callback_output_byte_limit();
    let mut attempt = OutputTransaction::new(state)?;
    let transaction = &mut attempt.transaction;
    lifecycle::arm(transaction, lifecycle_enabled, maximum)?;
    bind_source(transaction, input, execution_index, routing)?;
    transaction.native_amx_leg_execution = amx_legs.map(|bank| {
        crate::sumeragi::amx::NativeAmxLegExecution::new(bank, input, input_index as usize)
    });
    let mut result = match admitted {
        Ok(_) if quarantine_overflow => Err(TransactionRejectionReason::Validation(
            ValidationFail::NotPermitted("quarantine overflow".into()),
        )),
        Ok(accepted) => match ballot {
            Some(envelope) => {
                use crate::governance::parliament_anonymous::ballot_input::{
                    BallotInputOutcomeV1, execute_ballot_input,
                };
                // The proof alone authorizes the input: no instruction, fee, trigger or
                // callback runs. An invalid ballot is a verdict on the block and leaves no
                // row; a refusal the node cannot decide defers the block.
                match execute_ballot_input(transaction, envelope, input_index) {
                    Ok(BallotInputOutcomeV1::Accepted) => Ok(Vec::new()),
                    Ok(BallotInputOutcomeV1::Rejected(reason)) => {
                        Err(TransactionRejectionReason::AnonymousBallot(reason))
                    }
                    Err(error) if error.is_local() => {
                        iroha_logger::warn!(%error, input_index, "anonymous ballot input deferred");
                        return Err(ExecutionAttemptError::Deferred(
                            ivm::error::ExecutionDeferral::VerifierArtifactsUnavailable.into(),
                        ));
                    }
                    Err(error) => return Err(error.to_string().into()),
                }
            }
            None => match StateBlock::execute_accepted_transaction_in_overlay(
                accepted,
                transaction,
                cache,
                routing,
                policy_route,
                genesis,
            ) {
                Ok(sequence) => Ok(sequence),
                Err(ExecutionAttemptError::Rejected(reason)) => Err(reason),
                Err(ExecutionAttemptError::Deferred(reason)) => {
                    return Err(ExecutionAttemptError::Deferred(reason));
                }
            },
        },
        Err(reason) => Err(reason),
    };
    transaction
        .ensure_execution_ready()
        .map_err(ExecutionAttemptError::Deferred)?;
    let mut c10 = transaction.take_c10_execution();
    if transaction.fastpq_source_quota.intrinsic_rejected()? {
        if let Some(capture) = &mut c10 {
            capture.replace_failure();
        }
        result = Err(TransactionRejectionReason::Validation(
            ValidationFail::NotPermitted(
                crate::fastpq::source_reservation::admission::SOURCE_INTRINSIC_REJECTION.into(),
            ),
        ));
    }
    transaction
        .require_storage_admission()
        .map_err(|error| error.to_string())?;
    require_source(transaction, input, execution_index, routing)?;
    transaction.require_completed_execution_effect_owner()?;
    let effect_limit_rejection = transaction.execution_effect_limit_exceeded();
    let work = CompletedOutputWork::capture(transaction);
    let rejection_fee = transaction.take_execution_fee_settlement()?;
    let penalties = transaction.take_deferred_governance_ballot_penalties_v1();
    if result.is_ok() && !penalties.is_empty() {
        return Err("successful Network attempt retains rejection-only penalties".into());
    }
    let block_gas_rejection = result.is_ok()
        && !crate::gas::gas_components_fit_block_limit(
            gas_limit,
            [gas_before, work.gas, work.controller_record_gas],
        );
    if block_gas_rejection {
        let attempted =
            u128::from(gas_before) + u128::from(work.gas) + u128::from(work.controller_record_gas);
        result = Err(TransactionRejectionReason::Validation(
            ValidationFail::NotPermitted(format!(
                "block gas limit exceeded: {attempted} > {gas_limit}"
            )),
        ));
    }
    let lifecycle_overflow = completed_network_result_gate(
        transaction,
        &result,
        requires_forgery_success,
        requires_keepalive_success,
    )?;
    // The only rows of a ballot input are an empty success and its two ballot rejections
    // (design §3.6). No generic limit may manufacture another: such a block is abandoned.
    if ballot.is_some()
        && let Err(reason) = &result
        && !matches!(reason, TransactionRejectionReason::AnonymousBallot(_))
    {
        return Err(format!("an anonymous ballot input met a generic rejection: {reason}").into());
    }
    if let Err(reason) = result {
        transaction
            .callback_journal
            .discard_rejected(Hash::from(input.execution_call_hash()))?;
        transaction
            .contract_event_journal
            .discard_rejected(Hash::from(input.execution_call_hash()))?;
        drop(attempt);
        return complete_network_rejection(
            state,
            RejectedNetworkAttempt {
                inputs,
                input,
                input_index,
                execution_index,
                height,
                routing,
                reason,
                c10,
                work,
                penalties,
                block_gas_rejection,
                effect_limit_rejection,
                reservation,
            },
            rejection_fee.map(|basis| {
                move |transaction: &mut StateTransaction<'_, '_>,
                      signed: &iroha_data_model::transaction::SignedTransaction| {
                    basis.settle(transaction, signed)
                }
            }),
        )
        .map(|row| (row, None));
    }
    // The legacy returned DFS vector is not the capture owner. The actual
    // journal also retains nested by-call steps omitted from that vector.
    if transaction
        .world
        .external_event_buf
        .iter()
        .any(|event| matches!(event, EventBox::TriggerCompleted(_)))
    {
        return Err("Network completion bypassed its actual callback journal".into());
    }
    let call = Hash::from(input.execution_call_hash());
    let mut receipts = core::mem::take(&mut transaction.pending_batch_transfer_outcomes);
    let owned = receipts
        .remove(&HashOf::from_untyped_unchecked(call))
        .unwrap_or_default();
    if !receipts.is_empty() {
        return Err("Network receipts belong to another execution call".into());
    }
    let fee_receipt = transaction.pending_nexus_fee_receipt.take();
    let callback_capture = transaction.callback_journal.take(call)?;
    let event_capture = if matches!(callback_capture, DrainedCallbacks::OutputLimit) {
        transaction.contract_event_journal.discard_rejected(call)?;
        DrainedContractEvents::OutputLimit
    } else {
        let budget = transaction.execution_budget();
        transaction.contract_event_journal.take(call, &budget)?
    };
    let selected_c10 = c10.is_some();
    if selected_c10 {
        reservation.select_c10()?;
    }
    let output_limit = || -> Result<ExecutionOutputV1, String> {
        let terminal = ExecutionOutputV1::network_output_limit_rejection(input_index);
        if selected_c10 {
            terminal.into_c10_output_limit()
        } else {
            Ok(terminal)
        }
    };
    let (actual, journal_overflow) = match (callback_capture, event_capture) {
        (
            DrainedCallbacks::Complete { steps, completions },
            DrainedContractEvents::Complete(events),
        ) => {
            let mut result = TransactionResult::new(Ok(steps));
            result.set_batch_transfer_outcomes(owned);
            result.set_nexus_fee_receipt(fee_receipt);
            result.set_contract_events(events);
            (
                network_result_row(c10, input_index, result, completions),
                false,
            )
        }
        _ => (output_limit()?, true),
    };
    let overflow = journal_overflow || lifecycle_overflow;
    let unwrapped = actual;
    let mut custody;
    let actual;
    (actual, custody) = if overflow {
        (lifecycle::empty(output_limit()?, lifecycle_enabled), None)
    } else {
        lifecycle::take(transaction, unwrapped)?
    };
    actual.validate_structure(height, inputs)?;
    let (row, apply) = match reservation.finish(actual)? {
        ReservedExecutionOutput::Accepted(row) => (row, !overflow),
        ReservedExecutionOutput::OutputLimit(row) => (row, false),
    };
    if ballot.is_some() && !apply {
        // An accepted ballot whose empty row does not fit is never recorded as a failed
        // carrier: its corpus entry and its row are published together or not at all.
        return Err("an anonymous ballot output exceeded an execution output limit".into());
    }
    if (requires_forgery_success || requires_keepalive_success) && !apply {
        // A completed callback/event/output limit can reject an otherwise successful
        // handler. It is also R-EX: never publish a failed carrier without its evidence.
        // Original local reservation and journal refusals returned above remain local.
        return Err(if requires_keepalive_success {
            "Keepalive output failed at execution (K3)"
        } else {
            "SCCP forgery output failed at execution (R-EX)"
        }
        .into());
    }
    if apply {
        let transaction = &mut attempt.transaction;
        transaction
            .world
            .external_event_buf
            .try_reserve(row.completions().len())
            .map_err(|_| {
                ExecutionAttemptError::Deferred(
                    ivm::error::ExecutionDeferral::AllocationUnavailable.into(),
                )
            })?;
        for completion in row.completions() {
            transaction.world.external_event_buf.push(
                TriggerCompletedEvent::new(
                    completion.trigger_id.clone(),
                    HashOf::from_untyped_unchecked(call),
                    completion.callback_index,
                    completion.outcome.clone(),
                )
                .into(),
            );
        }
        if let Some(observation) = observation
            && custody.is_none()
            && genesis.is_none()
        {
            observation.capture(&attempt, input, &row, &work, routing, policy_route);
        }
        attempt.apply()?;
    } else {
        drop(attempt);
        custody = None;
    }
    work.account(state);
    Ok((row, custody))
}

/// A local capture refusal wins even when a special Network source also failed.
/// SCCP forgery events can invoke ordinary data callbacks for registered submitters.
pub(super) fn completed_network_result_gate(
    transaction: &StateTransaction<'_, '_>,
    result: &iroha_data_model::transaction::TransactionResultInner,
    requires_forgery_success: bool,
    requires_keepalive_success: bool,
) -> Result<bool, ExecutionAttemptError<String>> {
    let lifecycle_overflow = lifecycle::output_limit(transaction)?;
    if (requires_forgery_success || requires_keepalive_success)
        && let Err(reason) = result
    {
        // Local refusal has already returned Deferred. A completed deterministic
        // failure drops the overlay without rejection fee, output or partial evidence.
        // Preserve the original terminal cause and special-source diagnostic.
        let mut cause: &dyn std::error::Error = reason;
        while let Some(source) = cause.source() {
            cause = source;
        }
        let kind = if requires_keepalive_success {
            "Keepalive failed at execution (K2)"
        } else {
            "SCCP forgery evidence failed at execution (R-EX)"
        };
        return Err(format!("{kind}: {cause}").into());
    }
    Ok(lifecycle_overflow)
}

// These owners are created only after the original business overlay has been dropped.
// Keeping rejection fragments in this stage avoids reserving their complete transaction
// values on the active nested-execution stack. No allocation or lifetime changes are needed.
struct RejectedNetworkAttempt<'input, 'reservation, Inputs: ?Sized> {
    inputs: &'input Inputs,
    input: &'input TransactionEntrypoint,
    input_index: u32,
    execution_index: u64,
    height: u64,
    routing: RoutingDecision,
    reason: TransactionRejectionReason,
    c10: Option<crate::state::c10_execution::C10Execution>,
    work: CompletedOutputWork,
    penalties: Vec<crate::state::DeferredGovernanceBallotPenaltyV1>,
    block_gas_rejection: bool,
    effect_limit_rejection: bool,
    reservation: iroha_data_model::block::output_budget::ExecutionOutputReservation<'reservation>,
}

fn complete_network_rejection<
    Inputs: iroha_data_model::block::execution_output::ExecutionInputs + ?Sized,
>(
    state: &mut StateBlock<'_>,
    rejected: RejectedNetworkAttempt<'_, '_, Inputs>,
    settle_fee: Option<
        impl FnOnce(
            &mut StateTransaction<'_, '_>,
            &iroha_data_model::transaction::SignedTransaction,
        ) -> Result<bool, crate::executor::ExecutionFeeSettlementError>,
    >,
) -> Result<ExecutionOutputV1, ExecutionAttemptError<String>> {
    let lifecycle_enabled = state.lifecycle_output_enabled()?;
    let maximum = state.callback_output_byte_limit();
    let RejectedNetworkAttempt {
        inputs,
        input,
        input_index,
        execution_index,
        height,
        routing,
        reason,
        mut c10,
        mut work,
        penalties,
        block_gas_rejection,
        effect_limit_rejection,
        mut reservation,
    } = rejected;
    // Confidential work survives every completed attempt. Actual gas/fee
    // eligibility is decided from the real rejection, never its bounded row.
    let used_gas = work.gas;
    // A funded rejection can retain a controller record even with zero VM work.
    let record_gas = work.controller_record_gas;
    work.gas = 0;
    work.controller_record_gas = 0;
    work.account(state);
    let mut result = Err(reason);
    let mut funded_fee = None;
    let mut fee_receipt = None;
    let penalty_failure =
        settle_rejection_penalties(state, input, execution_index, routing, &penalties)?;
    let penalty_committed = penalty_failure.is_none();
    if let Some(reason) = penalty_failure {
        if let Some(capture) = &mut c10 {
            capture.replace_failure();
        }
        result = Err(reason);
    }
    if !block_gas_rejection && penalty_committed {
        if rejected_transaction_gas_is_accountable(used_gas, &result) {
            state.gas_used_in_block = state
                .gas_used_in_block
                .saturating_add(used_gas)
                .saturating_add(record_gas);
        }
        let chargeable = !matches!(
            &result,
            Err(TransactionRejectionReason::Validation(
                ValidationFail::InternalError(_)
            ))
        ) && !effect_limit_rejection;
        if let Some(signed) = signed_source(input)
            && chargeable
            && let Some(settle) = settle_fee
        {
            let mut fee = OutputTransaction::new(state)?;
            let transaction = &mut fee.transaction;
            lifecycle::arm(transaction, lifecycle_enabled, maximum)?;
            bind_source(transaction, input, execution_index, routing)?;
            // The test scope constrains the actual fee decoder after business rollback.
            #[cfg(test)]
            let settled = fee_decode_test_scope::run(|| {
                let settled = settle(transaction, signed);
                (
                    settled,
                    transaction.borrow_execution_deferral().map(|original| {
                        (
                            original.reason(),
                            original.decode_refusal().cloned(),
                            original.allocation_refusal().is_some(),
                        )
                    }),
                )
            });
            #[cfg(not(test))]
            let settled = settle(transaction, signed);
            // Fee settlement can retain a local refusal while returning an instruction
            // error placeholder. Preserve that original owner before interpreting any
            // completed result or quota failure. Dropping the output producer poisons
            // this disposable block; recovery retries from the original parent State.
            if !cfg!(all(test, sumeragi_core_mutation = "HC244"))
                && let Err(original) = transaction.ensure_execution_ready()
            {
                return Err(ExecutionAttemptError::Deferred(original));
            }
            let charged = match settled {
                Ok(charged) => Ok(charged),
                Err(crate::executor::ExecutionFeeSettlementError::Owner(error)) => {
                    return Err(error.into());
                }
                Err(crate::executor::ExecutionFeeSettlementError::Charge(error)) => {
                    Err(TransactionRejectionReason::Validation(error))
                }
            };
            if transaction.fastpq_source_quota.intrinsic_rejected()? {
                return Err("rejection fee exceeded its admitted complete source tail".into());
            }
            match charged {
                Ok(true) => {
                    require_rejection_fragment(transaction, input, execution_index, routing)?;
                    lifecycle::require_empty_native_policy(transaction)?;
                    fee_receipt = transaction.pending_nexus_fee_receipt.take();
                    funded_fee = Some(fee);
                }
                Ok(false) => drop(fee),
                Err(error) => {
                    drop(fee);
                    if let Some(capture) = &mut c10 {
                        capture.replace_failure();
                    }
                    result = Err(error);
                }
            }
        }
    }
    let mut result = TransactionResult::new(result);
    result.set_nexus_fee_receipt(fee_receipt);
    let actual = network_result_row(c10, input_index, result, Vec::new());
    if matches!(actual, ExecutionOutputV1::C10(_)) {
        reservation.select_c10()?;
    }
    actual.validate_structure(height, inputs)?;
    let actual = lifecycle::empty(actual, lifecycle_enabled);
    let row = reservation.finish_network_rejection(actual)?;
    // No charge becomes real before its exact receipt-bearing terminal fits.
    let applied_fee = funded_fee.map(OutputTransaction::apply).transpose()?;
    // A VM can exhaust its limit before paying for the first opcode.
    // Positive work already accounted for the controller above. With no
    // work gas, only the funded rejection keeps the first-use record.
    if used_gas == 0 && applied_fee.is_some() {
        state.gas_used_in_block = state.gas_used_in_block.saturating_add(record_gas);
    }
    Ok(row)
}

fn network_result_row(
    capture: Option<crate::state::c10_execution::C10Execution>,
    input_index: u32,
    result: TransactionResult,
    completions: Vec<iroha_data_model::block::execution_output::InvocationCompletionV1>,
) -> ExecutionOutputV1 {
    let result = match capture {
        None => result,
        Some(capture) => match capture.result(result) {
            Ok(result) => {
                return ExecutionOutputV1::C10(ExecutionOutputC10V1 {
                    source: ExecutionSourceC10V1::Network(input_index),
                    result,
                    completions,
                    trigger_lifecycle: None,
                });
            }
            Err(original) => original,
        },
    };
    ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
        input_index,
        result,
        completions,
    })
}

fn settle_rejection_penalties(
    state: &mut StateBlock<'_>,
    input: &TransactionEntrypoint,
    execution_index: u64,
    routing: RoutingDecision,
    penalties: &[crate::state::DeferredGovernanceBallotPenaltyV1],
) -> Result<Option<TransactionRejectionReason>, ExecutionAttemptError<String>> {
    if penalties.is_empty() {
        return Ok(None);
    }
    if signed_source(input).is_none() {
        return Ok(Some(TransactionRejectionReason::Validation(
            ValidationFail::InternalError(
                "deferred governance ballot penalty has no signed transaction".to_owned(),
            ),
        )));
    }
    let lifecycle_enabled = state.lifecycle_output_enabled()?;
    let maximum = state.callback_output_byte_limit();
    let mut penalty = OutputTransaction::new(state)?;
    let transaction = &mut penalty.transaction;
    lifecycle::arm(transaction, lifecycle_enabled, maximum)?;
    bind_source(transaction, input, execution_index, routing)?;
    #[cfg(test)]
    let applied = penalty_decode_test_scope::run(|| {
        let applied =
            StateBlock::stage_rejected_governance_ballot_penalties_v1(transaction, penalties);
        (
            applied,
            transaction.borrow_execution_deferral().map(|original| {
                (
                    original.reason(),
                    original.decode_refusal().cloned(),
                    original.allocation_refusal().is_some(),
                )
            }),
        )
    });
    #[cfg(not(test))]
    let applied = StateBlock::stage_rejected_governance_ballot_penalties_v1(transaction, penalties);
    // A failed penalty read can retain an instruction-layer placeholder while its
    // original local refusal lives only in this disposable transaction. Extract it
    // before quota/result projection or dropping the overlay can lose that owner.
    if !cfg!(all(test, sumeragi_core_mutation = "HC245"))
        && let Err(original) = transaction.ensure_execution_ready()
    {
        return Err(ExecutionAttemptError::Deferred(original));
    }
    if transaction.fastpq_source_quota.intrinsic_rejected()? {
        return Err("rejection penalty exceeded its admitted complete source tail".into());
    }
    match applied {
        Ok(()) => {
            require_rejection_fragment(transaction, input, execution_index, routing)?;
            lifecycle::require_empty_native_policy(transaction)?;
            penalty.apply()?;
            Ok(None)
        }
        Err(error) => {
            drop(penalty);
            Ok(Some(error))
        }
    }
}

fn signed_source(
    input: &TransactionEntrypoint,
) -> Option<&iroha_data_model::transaction::SignedTransaction> {
    match input {
        TransactionEntrypoint::External(signed) => Some(signed),
        TransactionEntrypoint::SealedReveal(reveal) => Some(reveal.signed_transaction()),
        TransactionEntrypoint::SealedCommitment(_) | TransactionEntrypoint::AnonymousBallot(_) => {
            None
        }
    }
}

fn bind_source(
    transaction: &mut StateTransaction<'_, '_>,
    input: &TransactionEntrypoint,
    index: u64,
    route: RoutingDecision,
) -> Result<(), String> {
    transaction.bind_sccp_forgery_source(input, index);
    transaction.current_entrypoint_index = Some(index);
    transaction.current_network_entrypoint_hash = Some(input.hash());
    transaction.tx_call_hash = Some(Hash::from(input.execution_call_hash()));
    transaction.current_tx_hash =
        signed_source(input).map(iroha_data_model::transaction::SignedTransaction::hash);
    transaction.current_lane_id = Some(route.lane_id);
    transaction.current_dataspace_id = Some(route.dataspace_id);
    transaction.world.current_dataspace_id = Some(route.dataspace_id);
    transaction.bind_original_fastpq_invocation_source(OwnedExecutionSource::new(
        Hash::from(input.execution_call_hash()),
        Some(route.lane_id),
        route.dataspace_id,
    ))
}

fn require_source(
    transaction: &StateTransaction<'_, '_>,
    input: &TransactionEntrypoint,
    index: u64,
    route: RoutingDecision,
) -> Result<(), String> {
    if transaction.current_entrypoint_index != Some(index)
        || transaction.current_network_entrypoint_hash != Some(input.hash())
        || transaction.tx_call_hash != Some(Hash::from(input.execution_call_hash()))
        || transaction.current_tx_hash
            != signed_source(input).map(iroha_data_model::transaction::SignedTransaction::hash)
        || transaction.current_lane_id != Some(route.lane_id)
        || transaction.current_dataspace_id != Some(route.dataspace_id)
        || transaction.world.current_dataspace_id != Some(route.dataspace_id)
    {
        return Err("Network execution changed its source or frozen route owner".into());
    }
    transaction.require_original_fastpq_invocation_source(OwnedExecutionSource::new(
        Hash::from(input.execution_call_hash()),
        Some(route.lane_id),
        route.dataspace_id,
    ))
}

fn require_rejection_fragment(
    transaction: &StateTransaction<'_, '_>,
    input: &TransactionEntrypoint,
    index: u64,
    route: RoutingDecision,
) -> Result<(), String> {
    require_source(transaction, input, index, route)?;
    if !transaction.callback_journal.allows_apply()
        || !transaction.pending_batch_transfer_outcomes.is_empty()
        || transaction
            .world
            .external_event_buf
            .iter()
            .any(|event| matches!(event, EventBox::TriggerCompleted(_)))
    {
        return Err("rejection settlement retained rejected business capture".into());
    }
    Ok(())
}

/// Exercise a real cumulative decoder refusal only at the original fee-settlement boundary.
#[cfg(test)]
pub(super) mod fee_decode_test_scope {
    type RefusalObservation = (
        ivm::error::ExecutionDeferral,
        Option<norito::core::DecodeLocalRefusal>,
        bool,
    );
    use std::cell::RefCell;

    #[derive(Default)]
    struct Probe {
        enabled: bool,
        calls: usize,
        deferred: Option<RefusalObservation>,
    }

    thread_local! {
        static PROBE: RefCell<Probe> = RefCell::new(Probe::default());
    }

    /// Restore the test scope even when a causal assertion unwinds.
    pub struct Guard;

    impl Guard {
        /// Observe the actual fee invocation and its transaction-local refusal.
        #[expect(
            clippy::unused_self,
            reason = "The thread-bound guard must remain borrowed while accessing its scoped test observer"
        )]
        pub(crate) fn observe(&self) -> (usize, Option<RefusalObservation>) {
            PROBE.with(|probe| {
                let probe = probe.borrow();
                (probe.calls, probe.deferred.clone())
            })
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            PROBE.with(|probe| *probe.borrow_mut() = Probe::default());
        }
    }

    /// Limit original fee decoders only while this test-thread guard is alive.
    pub fn refuse_actual_fee_decode() -> Guard {
        PROBE.with(|probe| {
            let mut probe = probe.borrow_mut();
            assert!(!probe.enabled, "fee decoder probe cannot nest");
            *probe = Probe {
                enabled: true,
                ..Probe::default()
            };
        });
        Guard
    }

    /// Run the original fee settlement and observe its actual retained refusal.
    pub(super) fn run<T>(settle: impl FnOnce() -> (T, Option<RefusalObservation>)) -> T {
        if !PROBE.with(|probe| probe.borrow().enabled) {
            return settle().0;
        }
        // This is the existing caller-scoped Norito cumulative limit. It does not
        // manufacture a physical allocation pool or fabricate a fee error.
        let (result, deferred) = norito::core::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
            settle,
        );
        PROBE.with(|probe| {
            let mut probe = probe.borrow_mut();
            probe.calls += 1;
            probe.deferred = deferred;
        });
        result
    }
}

/// Exercise a real cumulative decoder refusal only at the original penalty-settlement boundary.
#[cfg(test)]
pub(super) mod penalty_decode_test_scope {
    type RefusalObservation = (
        ivm::error::ExecutionDeferral,
        Option<norito::core::DecodeLocalRefusal>,
        bool,
    );
    use std::cell::RefCell;

    #[derive(Default)]
    struct Probe {
        enabled: bool,
        calls: usize,
        deferred: Option<RefusalObservation>,
    }

    thread_local! {
        static PROBE: RefCell<Probe> = RefCell::new(Probe::default());
    }

    /// Restore the test scope even when a causal assertion unwinds.
    pub struct Guard;

    impl Guard {
        /// Observe the actual penalty invocation and its transaction-local refusal.
        #[expect(
            clippy::unused_self,
            reason = "The thread-bound guard must remain borrowed while accessing its scoped test observer"
        )]
        pub(crate) fn observe(&self) -> (usize, Option<RefusalObservation>) {
            PROBE.with(|probe| {
                let probe = probe.borrow();
                (probe.calls, probe.deferred.clone())
            })
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            PROBE.with(|probe| *probe.borrow_mut() = Probe::default());
        }
    }

    /// Limit original penalty decoders only while this test-thread guard is alive.
    pub fn refuse_actual_penalty_decode() -> Guard {
        PROBE.with(|probe| {
            let mut probe = probe.borrow_mut();
            assert!(!probe.enabled, "penalty decoder probe cannot nest");
            *probe = Probe {
                enabled: true,
                ..Probe::default()
            };
        });
        Guard
    }

    /// Run the original penalty settlement and observe its actual retained refusal.
    pub(super) fn run<T>(settle: impl FnOnce() -> (T, Option<RefusalObservation>)) -> T {
        if !PROBE.with(|probe| probe.borrow().enabled) {
            return settle().0;
        }
        // This is the existing caller-scoped Norito cumulative limit. It does not
        // manufacture a physical allocation pool or fabricate a penalty error.
        let (result, deferred) = norito::core::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
            settle,
        );
        PROBE.with(|probe| {
            let mut probe = probe.borrow_mut();
            probe.calls += 1;
            probe.deferred = deferred;
        });
        result
    }
}

#[cfg(test)]
mod same_entrypoint_tests {
    use super::*;

    #[test]
    fn frozen_admission_slot_excludes_genesis_custody() {
        type Slot = FrozenNetworkSource<'static>;
        type Verdict =
            Result<AdmittedEntrypoint<'static>, ExecutionAttemptError<TransactionRejectionReason>>;
        let fields = size_of::<Option<Verdict>>()
            + size_of::<RoutingDecision>()
            + size_of::<QuarantineAdmission>();
        // A slot has at most two internal gaps plus trailing padding.
        let ceiling = fields + 3 * (align_of::<Slot>() - 1);
        assert!(size_of::<Slot>() <= ceiling);
    }

    #[test]
    fn execution_runs_split_only_at_existing_pass_boundaries() {
        let split = |order: &[usize]| {
            let runs = execution_runs(
                order.len(),
                Some(order),
                norito::core::unmetered_encode_root(),
                std::iter::repeat(None),
            );
            (runs.prefix, runs.lead())
        };
        for (count, expected) in [
            (0, (0, 0)),
            (7, (7, 7)),
            (8, (4, 8)),
            (63, (31, 63)),
            (64, (32, 32)),
            (127, (63, 63)),
            (128, (64, 64)),
            (255, (127, 127)),
            (256, (128, 128)),
            (1023, (128, 128)),
            (1024, (128, 128)),
            (6144, (128, 1152)),
            (20_000, (128, 3200)),
        ] {
            let mut order: Vec<_> = (0..count).collect();
            assert_eq!(split(&order), expected);
            if count >= 8 {
                let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 32);
                norito::core::with_decode_limits_scope(limits, || {
                    assert_eq!(split(&order), (expected.0, count));
                });
                order.swap(0, count - 1);
                assert_eq!(split(&order), (count, count));
            }
        }
    }

    use iroha_data_model::{isi::Log, transaction::TransactionBuilder};
    use iroha_logger::Level;

    fn entrypoint(message: &str) -> TransactionEntrypoint {
        let (authority, keypair) = iroha_test_samples::gen_account_in("wonderland");
        let network_id = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed(
                [0x15; iroha_crypto::Hash::LENGTH],
            )),
        );
        TransactionEntrypoint::External(
            TransactionBuilder::new(
                network_id,
                authority,
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, message.to_owned())])
            .sign(keypair.private_key()),
        )
    }

    #[test]
    fn identity_short_circuits_and_distinct_values_compare_structurally() {
        let input = entrypoint("same");
        assert!(same_entrypoint(&input, &input));
        assert!(same_entrypoint(&input.clone(), &input));
        assert!(!same_entrypoint(&entrypoint("other"), &input));
    }
}
