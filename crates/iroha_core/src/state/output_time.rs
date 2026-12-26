//! Actual frozen Time matching under the common internal invocation owner.

use super::internal::{InternalInvocation, InternalOutputDisposition};
use super::*;
use crate::smartcontracts::isi::triggers::set::{
    SetReadOnly, invocation_identity::time_trigger_use_v1, time_trigger_action_is_due,
};
use crate::smartcontracts::isi::triggers::specialized::LoadedActionTrait as _;
use iroha_data_model::{
    block::execution_output::TimeInvocationV1,
    events::{EventBox, time::TimeEvent},
    trigger::TriggerId,
};
use mv::storage::StorageReadOnly;

impl ExecutionOutputProducer<'_, '_, '_> {
    /// Consume the actual frozen Time schedule once after prior output phases.
    /// No caller supplies an event, index, descriptor, result or skip count.
    pub(super) fn execute_scheduled_time_outputs(
        &mut self,
    ) -> Result<(), ExecutionOutputAttemptError> {
        let result = (|| {
            if self.failed || self.time_started || self.network_resolved.iter().any(|done| !done) {
                return Err("Time phase is repeated or has unresolved prior work".into());
            }
            self.time_started = true;
            // Even zero-count release verifies prior phases before maintenance.
            self.budget
                .as_mut()
                .ok_or("output budget already consumed")?
                .skip_uninvoked(ExecutionOutputPhase::Time, self.unused_time)?;
            self.unused_time = 0;
            let (event, maximum) = self.state.prepare_owned_time_phase(&self.source.header())?;
            let height = self.source.header().height().get();
            let now = u64::try_from(self.source.header().creation_time().as_millis())
                .map_err(|_| "Time timestamp exceeds u64")?;
            let mut matched = Vec::new();
            matched.try_reserve_exact(maximum).map_err(|_| {
                ExecutionOutputAttemptError::Deferred(
                    ivm::error::ExecutionDeferral::AllocationUnavailable.into(),
                )
            })?;
            let deferred = crate::state::c10_trigger_runtime::fill_time_schedule(
                &self.state.world,
                &event,
                height,
                now,
                maximum,
                &mut matched,
            )?;
            if matched.len() > maximum {
                return Err("Time matcher exceeded its frozen capacity".into());
            }
            if !deferred.is_empty() {
                self.defer_unselected_bills(&deferred, now)?;
            }
            let unused = maximum - matched.len();
            self.budget
                .as_mut()
                .ok_or("output budget already consumed")?
                .skip_uninvoked(
                    ExecutionOutputPhase::Time,
                    u32::try_from(unused).map_err(|_| "Time count exceeds u32")?,
                )?;
            let mut suppressed = std::collections::BTreeSet::new();
            for (schedule_index, id) in matched.into_iter().enumerate() {
                if suppressed.contains(&id) {
                    self.skip_uninvoked(ExecutionOutputPhase::Time, 1)?;
                    continue;
                }
                if self.try_apply_time_output(
                    &(id.clone()),
                    event,
                    u32::try_from(schedule_index)
                        .map_err(|_| "Time schedule position exceeds u32")?,
                )? {
                    suppressed.insert(id);
                }
            }
            Ok(())
        })();
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    // Native Time maintenance runs once, on the same frozen registrations and
    // before any callback can replace an ID. No invocation, retry, payment or
    // autonomous attempt is created here. A discarded block drops this update.
    fn defer_unselected_bills(
        &mut self,
        deferred: &[TriggerId],
        next_interval: u64,
    ) -> Result<(), ExecutionOutputAttemptError> {
        use crate::smartcontracts::isi::triggers::BILLING_DEFERRED_AT_MS;
        use iroha_model_base::name::Name;
        use iroha_primitives::json::Json;

        let key: Name = BILLING_DEFERRED_AT_MS
            .parse()
            .map_err(|_| "invalid billing metadata key")?;
        let at = Json::from(next_interval);
        let mut tx = self.state.try_transaction()?;
        for id in deferred {
            tx.world
                .triggers
                .inspect_by_id_mut(id, |action| {
                    action.metadata_mut().insert(key.clone(), at.clone());
                })
                .ok_or("deferred billing registration disappeared before Time execution")?;
        }
        tx.prepare_apply()?;
        tx.apply_prepared();
        Ok(())
    }

    // True means the existing retry policy suppresses later occurrences this block.
    fn try_apply_time_output(
        &mut self,
        id: &TriggerId,
        event: TimeEvent,
        schedule_index: u32,
    ) -> Result<bool, ExecutionAttemptError<String>> {
        let height = self.source.header().height().get();
        let now = u64::try_from(self.source.header().creation_time().as_millis())
            .map_err(|_| "Time timestamp exceeds u64")?;
        let (authority, executable, retry, c10_identity) = if let Some(stored) =
            self.state.world.c10_triggers.get(id)
        {
            if crate::state::c10_trigger_runtime::time_occurrences(stored, &event, height, now) == 0
            {
                self.skip_uninvoked(ExecutionOutputPhase::Time, 1)?;
                return Ok(false);
            }
            let action = &stored.trigger().action;
            (
                action.authority().clone(),
                crate::runtime::deferred_consent::trigger_executable_ref(action.executable())
                    .map_err(|e| e.to_string())?,
                action.retry_policy().is_some(),
                if self.lifecycle {
                    None
                } else {
                    Some(crate::state::c10_trigger_runtime::identity(stored, height)?)
                },
            )
        } else if let Some(action) = self
            .state
            .world
            .triggers
            .time_triggers()
            .get(id)
            .filter(|action| time_trigger_action_is_due(action, &event, height, now))
        {
            (
                action.authority.clone(),
                action.executable().clone(),
                action.retry_policy.is_some(),
                None,
            )
        } else {
            self.skip_uninvoked(ExecutionOutputPhase::Time, 1)?;
            return Ok(false);
        };
        if !crate::runtime::deferred_consent::trigger_ready(&self.state.world, id, height) {
            self.skip_uninvoked(ExecutionOutputPhase::Time, 1)?;
            return Ok(false);
        }
        let source = if self.lifecycle {
            Some(lifecycle::internal_source(
                self.state,
                id,
                height,
                iroha_data_model::block::execution_output::TriggerLifecycleStateKindV1::Time,
            )?)
        } else {
            None
        };
        let invocation = TimeInvocationV1 {
            schedule_index,
            event,
            trigger: match &source {
                Some(source) => source.identity().clone(),
                None => match c10_identity {
                    Some(identity) => identity,
                    None => time_trigger_use_v1(&self.state.world.triggers, id, height)?,
                },
            },
        };
        let disposition = self.try_apply_internal_family(
            InternalInvocation::Time(invocation),
            crate::state::c10_trigger_runtime::CallbackEvent::Event(&EventBox::Time(event)),
            &authority,
            &executable,
            source,
        )?;
        Ok(disposition == InternalOutputDisposition::Rejected && retry)
    }
}
