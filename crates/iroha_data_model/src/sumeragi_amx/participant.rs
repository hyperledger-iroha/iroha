//! The participant (dataspace) side of AMX (§11.3, §11.6, §11.7): the dataspace's AMX World
//! state and its deterministic transitions over an explicit escrow interface ([`AmxEscrow`]),
//! which the dataspace's executor implements over its own World.
//!
//! **Prepare.** A participant includes `X` with a proof of the global chain's `Begin`. Execution
//! verifies the proof with the participant's tracker of the global instance, rejects a second
//! inclusion of `x`, and either escrows the state its leg touches (`Yes` with the effects hash) or
//! records `No`. It records `No` and escrows nothing when it already holds the global decision
//! for `x`. A `Prepare` after the deadline is rejected once the participant has verified a global
//! block beyond it: the global chain has then decided `x`, and without this vote only `Abort`.
//!
//! **Settle.** A later block includes the decision proof; execution applies (`Commit`) or releases
//! (`Abort`) a `Yes` escrow exactly once. **This is the only way a `Yes` escrow is released**: no
//! local timeout and no operator action. A decision for a transaction the participant has not
//! prepared is held, so a later `Prepare` of it records `No`.
//!
//! **Bounds.** Entries leave the state once the participant has verified a global block beyond
//! the transaction's deadline (prepared entries, except an unsettled `Yes` escrow, which only its
//! decision proof closes) or beyond the decision's height plus [`MAX_AMX_DEADLINE_WINDOW`] (held
//! decisions): no valid `Prepare` of such a transaction can follow, because the global chain
//! decided it by `d + 1` and `d` is at most the window after its `Begin`. A decision proof of a
//! dropped entry is then only held.
//! Authenticated epoch contexts intersecting an unresolved `Yes` decision's bounded global
//! height interval survive committee eviction and restart until that obligation is closed.

use iroha_model_base::topology::DataSpaceId;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use super::{
    AmxDecisionV1, AmxError, AmxForeignInstanceV1, AmxHandoffOutcome, AmxHandoffProofV1, AmxLegV1,
    AmxOutcomeV1, AmxPreparedV1, AmxRecordProofV1, AmxRecordV1, AmxTransactionV1, AmxVoteV1,
    MAX_AMX_DEADLINE_WINDOW, MAX_AMX_PENDING,
};
use crate::{DeriveJsonDeserialize, DeriveJsonSerialize, sumeragi::epoch::ValidatorEpochContextV1};

// Each obligation intersects at most one distinct epoch per admissible decision height.
const MAX_DECISION_CONTEXTS: u64 = MAX_AMX_PENDING as u64 * (MAX_AMX_DEADLINE_WINDOW + 2);

/// The dataspace executor's side of AMX: escrow, apply and release a leg's effects.
///
/// Implementations are deterministic functions of the dataspace's committed state and must be
/// atomic per call: every error leaves its ledger and original retained owners unchanged.
/// Local resource refusal is an error, never a protocol `No` vote or successful settlement.
pub trait AmxEscrow {
    /// The host's typed failure, retaining resource refusal separately from invalid input.
    type Error;

    /// Escrow (lock) the state `leg` of transaction `tx` touches and return the hash of the
    /// escrowed effects, or `None` if the leg cannot be escrowed (the vote is `No`).
    ///
    /// # Errors
    /// A local host failure leaves the ledger unchanged and must not become a `No` vote.
    fn escrow(&mut self, tx: &[u8; 32], leg: &AmxLegV1) -> Result<Option<[u8; 32]>, Self::Error>;
    /// Apply the escrowed effects of `tx`: the global chain committed it.
    ///
    /// # Errors
    /// A local host failure preserves the original escrow for the same decision to retry.
    fn apply(&mut self, tx: &[u8; 32]) -> Result<(), Self::Error>;
    /// Release the escrow of `tx`, restoring the touched state: the global chain aborted it.
    ///
    /// # Errors
    /// A local host failure preserves the original escrow for the same decision to retry.
    fn release(&mut self, tx: &[u8; 32]) -> Result<(), Self::Error>;
}

/// A rejected AMX proof/transition or an unchanged escrow operation to retry at the host.
/// This runtime error is not a wire value and does not change the AMX record layout.
#[derive(Debug, thiserror::Error)]
pub enum AmxParticipantError<E> {
    /// The protocol input or participant state rejected the requested transition.
    #[error(transparent)]
    Protocol(AmxError),
    /// A local proof decoder refused before changing escrow or participant state.
    #[error("local AMX participant decoder resource refusal: {0}")]
    Resource(#[source] norito::core::DecodeAttemptError),
    /// The host refused without changing escrow or participant state.
    #[error("AMX escrow operation failed: {0}")]
    Escrow(E),
}

impl<E> From<AmxError> for AmxParticipantError<E> {
    fn from(error: AmxError) -> Self {
        match error {
            AmxError::Resource(resource) => Self::Resource(resource),
            other => Self::Protocol(other),
        }
    }
}

/// A prepared transaction: its deadline, this participant's vote and, once settled, the global
/// decision.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sumeragi_amx::AmxPreparedEntryV1")]
pub struct AmxPreparedEntryV1 {
    /// Transaction id `x`.
    #[norito(
        with = "crate::json_helpers::fixed_bytes_hex",
        bounded_with = "crate::json_helpers::fixed_bytes_hex::serialize_bounded"
    )]
    pub tx: [u8; 32],
    /// Authenticated global height `b` of this transaction's `Begin`.
    pub begun_at: u64,
    /// Authenticated Global timestamp of the original Begin.
    pub begun_time_ms: u64,
    /// Global deadline height `d`.
    pub deadline: u64,
    /// Exclusive Global ledger-time expiry authenticated by Begin.
    pub expires_at_ms: u64,
    /// This participant's recorded vote.
    pub vote: AmxVoteV1,
    /// The applied global decision, once settled.
    #[norito(required)]
    pub settled: Option<AmxOutcomeV1>,
}

/// A global decision held for a transaction this participant has not prepared.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sumeragi_amx::AmxHeldDecisionV1")]
pub struct AmxHeldDecisionV1 {
    /// The decision.
    pub decision: AmxDecisionV1,
    /// Global height of the block that recorded it.
    pub height: u64,
}

/// What settling a decision did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AmxSettleOutcome {
    /// The `Yes` escrow was applied.
    Applied,
    /// The `Yes` escrow was released.
    Released,
    /// The participant voted `No`: nothing was escrowed.
    Closed,
    /// The transaction is not prepared here: the decision is held for a later `Prepare`.
    Held,
}

/// A participant dataspace's AMX World state.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sumeragi_amx::AmxParticipantStateV1")]
pub struct AmxParticipantStateV1 {
    /// This dataspace.
    pub dataspace: DataSpaceId,
    /// The tracked committees of the global chain's instance.
    pub global: AmxForeignInstanceV1,
    /// Highest global height of a verified global block.
    pub global_height: u64,
    /// Prepared transactions (`prepared_Di`, settled ones carry their decision), ascending.
    pub prepared: Vec<AmxPreparedEntryV1>,
    /// Decisions held for transactions not prepared here, ascending by transaction.
    pub held: Vec<AmxHeldDecisionV1>,
    /// Authenticated evicted global contexts needed by unresolved `Yes` decisions, in epoch
    /// order. These are authority only as part of authenticated participant State recovery.
    pub decision_contexts: Vec<ValidatorEpochContextV1>,
}

fn rejected(reason: &'static str) -> AmxError {
    AmxError::State(reason)
}

impl AmxParticipantStateV1 {
    /// A participant with no AMX history, tracking the global chain from `global`.
    #[must_use]
    pub fn new(dataspace: DataSpaceId, global: AmxForeignInstanceV1) -> Self {
        Self {
            dataspace,
            global,
            global_height: 0,
            prepared: Vec::new(),
            held: Vec::new(),
            decision_contexts: Vec::new(),
        }
    }

    /// The prepared entry of `tx`.
    #[must_use]
    pub fn entry(&self, tx: &[u8; 32]) -> Option<&AmxPreparedEntryV1> {
        self.prepared
            .binary_search_by(|entry| entry.tx.cmp(tx))
            .ok()
            .map(|index| &self.prepared[index])
    }

    /// Check the stored invariants and complete retained decision intervals.
    ///
    /// This checks structure, not the historical authentication of serialized authority.
    /// Restored values require authenticated enclosing State or replay of the original
    /// certified handoffs; an individually valid committee or sparse archive is not a proof.
    ///
    /// # Errors
    /// The first violated invariant.
    pub fn validate(&self) -> Result<(), AmxError> {
        self.global.validate()?;
        if self.global.result_scope != crate::sumeragi_finality::CertifiedResultScope::TairaGlobal {
            return Err(rejected("coordinator tracker must name the global root"));
        }
        if self.prepared.len() > MAX_AMX_PENDING
            || self.held.len() > MAX_AMX_PENDING
            || u64::try_from(self.decision_contexts.len())
                .map_or(true, |count| count > MAX_DECISION_CONTEXTS)
        {
            return Err(rejected("participant state exceeds its bounds"));
        }
        if self
            .prepared
            .windows(2)
            .any(|pair| pair[0].tx >= pair[1].tx)
            || self
                .held
                .windows(2)
                .any(|pair| pair[0].decision.tx >= pair[1].decision.tx)
            || self
                .held
                .iter()
                .any(|held| self.entry(&held.decision.tx).is_some())
        {
            return Err(rejected("participant entries are not strictly ascending"));
        }
        for entry in &self.prepared {
            if entry.begun_at >= entry.deadline
                || entry.deadline - entry.begun_at > MAX_AMX_DEADLINE_WINDOW
                || entry.expires_at_ms <= entry.begun_time_ms
            {
                return Err(rejected("prepared decision interval exceeds its bounds"));
            }
        }
        let oldest_live = self
            .global
            .previous
            .as_ref()
            .unwrap_or(&self.global.current);
        let mut needs_context = decision_context_filter(&self.prepared);
        let mut prior: Option<&ValidatorEpochContextV1> = None;
        for context in &self.decision_contexts {
            context.validate().map_err(AmxError::Anchor)?;
            let overlaps_live_height_range =
                context.authorization.last_height >= oldest_live.authorization.first_height;
            if context.authorization.epoch >= oldest_live.authorization.epoch
                || overlaps_live_height_range
                || context.network_id != self.global.current.network_id
                || context.mode != self.global.current.mode
                || context.da_layout != self.global.current.da_layout
                || !needs_context(context)
            {
                return Err(rejected(
                    "retained decision context is outside its obligations",
                ));
            }
            if let Some(previous) = prior {
                let overlaps_previous_height_range =
                    previous.authorization.last_height >= context.authorization.first_height;
                if previous.authorization.epoch >= context.authorization.epoch
                    || overlaps_previous_height_range
                {
                    return Err(rejected("decision contexts are not strictly ascending"));
                }
                if previous.authorization.epoch.checked_add(1) == Some(context.authorization.epoch)
                {
                    context
                        .validate_successor(previous)
                        .map_err(AmxError::Anchor)?;
                }
            }
            prior = Some(context);
        }
        if let Some(previous) = prior
            && previous.authorization.epoch.checked_add(1) == Some(oldest_live.authorization.epoch)
        {
            oldest_live
                .validate_successor(previous)
                .map_err(AmxError::Anchor)?;
        }
        if !self.covers_decision_intervals(oldest_live.authorization.first_height) {
            return Err(rejected(
                "unresolved Yes is missing authenticated decision context",
            ));
        }
        Ok(())
    }

    // The caller has validated the epoch relationships and checked the archive's
    // ascending, disjoint height ranges. The two live epochs, when present, are consecutive.
    fn covers_decision_intervals(&self, mut contiguous_start: u64) -> bool {
        let tip = self.global.current.authorization.last_height;
        let mut older = self.decision_contexts.as_slice();
        while let Some((last, rest)) = older.split_last() {
            if last.authorization.last_height.checked_add(1) != Some(contiguous_start) {
                break;
            }
            contiguous_start = last.authorization.first_height;
            older = rest;
        }

        self.prepared
            .iter()
            .filter(|entry| unresolved_yes(entry))
            .all(|entry| {
                if entry.begun_at >= contiguous_start {
                    // This whole suffix is present, up to the latest height we can authenticate.
                    return entry.begun_at <= tip;
                }
                let end = entry.deadline.saturating_add(1);
                // A gap separates the older runs from the contiguous suffix.
                if end >= contiguous_start {
                    return false;
                }
                let mut needed = entry.begun_at;
                let start =
                    older.partition_point(|context| context.authorization.last_height < needed);
                for context in &older[start..] {
                    if context.authorization.first_height > needed {
                        return false;
                    }
                    if context.authorization.last_height >= end {
                        return true;
                    }
                    needed = context.authorization.last_height + 1;
                }
                false
            })
    }

    /// Whether an authenticated context intersects any unresolved `Yes` decision interval.
    /// Native executors use this before admitting the evicted context into their original pool.
    #[must_use]
    pub fn needs_decision_context(&self, context: &ValidatorEpochContextV1) -> bool {
        self.prepared
            .iter()
            .any(|entry| requires_context(entry, context))
    }

    /// Reclaim archived authority once no unresolved `Yes` can need it. This never changes
    /// escrow or discards the authority of an unresolved obligation because time elapsed.
    pub fn prune_decision_contexts(&mut self) {
        self.decision_contexts
            .retain(decision_context_filter(&self.prepared));
    }

    /// Prepare `transaction` with the proof of its `Begin` (§11.3); the returned `Prepared`
    /// record is a World write of the executing block.
    ///
    /// # Errors
    /// The proof is not a verified `Begin` of this transaction naming this participant, the
    /// transaction was already prepared (a second inclusion), its deadline is behind a verified
    /// global block, the retained entries fill the table, or the host refused escrow.
    pub fn prepare<E: AmxEscrow>(
        &mut self,
        escrow: &mut E,
        transaction: &AmxTransactionV1,
        begin: &AmxRecordProofV1,
    ) -> Result<AmxRecordV1, AmxParticipantError<E::Error>> {
        let AmxRecordV1::Begin(record) = &begin.record else {
            return Err(AmxError::Record("a Prepare needs a Begin proof").into());
        };
        if !record.matches(transaction) {
            return Err(AmxError::Record("the Begin is not this transaction's").into());
        }
        let leg = transaction
            .leg(self.dataspace)
            .ok_or_else(|| rejected("this dataspace is not a participant"))?;
        let verified = self.global.verify_record(begin)?;
        let begun_time_ms = verified.certified_result().header().timestamp_ms();
        if record.expires_at_ms <= begun_time_ms {
            return Err(rejected("the expiry does not follow its authenticated Begin").into());
        }
        if record.deadline <= verified.height
            || record.deadline - verified.height > MAX_AMX_DEADLINE_WINDOW
        {
            return Err(rejected("the deadline is not within the admitted window").into());
        }
        if self.entry(&record.tx).is_some() {
            return Err(rejected("the transaction was already prepared").into());
        }
        let global_height = self.global_height.max(verified.height);
        if record.deadline < global_height {
            return Err(rejected("the transaction is past its deadline").into());
        }
        if !fits_after_pruning(&self.prepared, |entry| {
            entry.deadline >= global_height || unresolved_yes(entry)
        }) {
            return Err(rejected("too many prepared transactions").into());
        }
        let held = self
            .held
            .binary_search_by(|held| held.decision.tx.cmp(&record.tx))
            .ok();
        let vote = if held.is_some() {
            AmxVoteV1::No
        } else {
            escrow
                .escrow(&record.tx, leg)
                .map_err(AmxParticipantError::Escrow)?
                .map_or(AmxVoteV1::No, AmxVoteV1::Yes)
        };
        let held = held.map(|slot| self.held.remove(slot));
        // Only a successful host call may publish the authenticated height and reclaim
        // rows. The new Begin uses a live epoch, never an evicted decision context.
        // Prune before insertion so even a full prepaid table needs no extra slot.
        self.observe(global_height);
        let index = self.prepared.partition_point(|entry| entry.tx < record.tx);
        self.prepared.insert(
            index,
            AmxPreparedEntryV1 {
                tx: record.tx,
                begun_at: verified.height,
                begun_time_ms,
                deadline: record.deadline,
                expires_at_ms: record.expires_at_ms,
                vote,
                settled: held.map(|held| held.decision.outcome),
            },
        );
        Ok(AmxRecordV1::Prepared(AmxPreparedV1 {
            tx: record.tx,
            participant: self.dataspace,
            vote,
        }))
    }

    /// Settle with the proof of the global decision (§11.6): a `Yes` escrow is applied on
    /// `Commit` and released on `Abort`, exactly once.
    ///
    /// # Errors
    /// The proof is not a verified `Decision`, the transaction is already settled or its
    /// decision already held, the held decisions are full, or the host refused settlement.
    /// A host error keeps the original prepared entry and verified-height cursor unchanged.
    pub fn settle<E: AmxEscrow>(
        &mut self,
        escrow: &mut E,
        decision: &AmxRecordProofV1,
    ) -> Result<AmxSettleOutcome, AmxParticipantError<E::Error>> {
        let AmxRecordV1::Decision(record) = &decision.record else {
            return Err(AmxError::Record("a settlement needs a Decision proof").into());
        };
        let slot = self
            .prepared
            .binary_search_by(|entry| entry.tx.cmp(&record.tx));
        let contexts = if slot.is_ok_and(|index| unresolved_yes(&self.prepared[index])) {
            self.decision_contexts.as_slice()
        } else {
            &[]
        };
        let verified = self
            .global
            .verify_record_with_contexts(decision, contexts)?;
        if let Ok(index) = slot {
            let entry = &self.prepared[index];
            let last = match record.outcome {
                AmxOutcomeV1::Commit => entry.deadline,
                AmxOutcomeV1::Abort => entry.deadline.saturating_add(1),
            };
            let decision_time_ms = verified.certified_result().header().timestamp_ms();
            if verified.height < entry.begun_at
                || verified.height > last
                || decision_time_ms < entry.begun_time_ms
                || (record.outcome == AmxOutcomeV1::Commit
                    && decision_time_ms >= entry.expires_at_ms)
            {
                return Err(
                    rejected("the decision is outside its authenticated obligation").into(),
                );
            }
        }
        let outcome = match slot {
            Ok(index) => self.settle_prepared(escrow, index, record)?,
            Err(_) => self.hold(*record, verified.height)?,
        };
        self.observe(verified.height);
        Ok(outcome)
    }

    /// Settle the prepared entry at `index` with `decision`: apply or release a `Yes` escrow.
    fn settle_prepared<E: AmxEscrow>(
        &mut self,
        escrow: &mut E,
        index: usize,
        decision: &AmxDecisionV1,
    ) -> Result<AmxSettleOutcome, AmxParticipantError<E::Error>> {
        let entry = &mut self.prepared[index];
        if entry.settled.is_some() {
            return Err(rejected("the transaction was already settled").into());
        }
        let outcome = match (entry.vote, decision.outcome) {
            (AmxVoteV1::Yes(_), AmxOutcomeV1::Commit) => {
                escrow
                    .apply(&decision.tx)
                    .map_err(AmxParticipantError::Escrow)?;
                AmxSettleOutcome::Applied
            }
            (AmxVoteV1::Yes(_), AmxOutcomeV1::Abort) => {
                escrow
                    .release(&decision.tx)
                    .map_err(AmxParticipantError::Escrow)?;
                AmxSettleOutcome::Released
            }
            (AmxVoteV1::No, _) => AmxSettleOutcome::Closed,
        };
        entry.settled = Some(decision.outcome);
        Ok(outcome)
    }

    /// Hold the decision of a transaction not prepared here, recorded at global `height`.
    fn hold(&mut self, decision: AmxDecisionV1, height: u64) -> Result<AmxSettleOutcome, AmxError> {
        let Err(mut slot) = self
            .held
            .binary_search_by(|held| held.decision.tx.cmp(&decision.tx))
        else {
            return Err(rejected("the decision is already held"));
        };
        if self.held.len() >= MAX_AMX_PENDING {
            let global_height = self.global_height.max(height);
            let keep = |held: &AmxHeldDecisionV1| {
                held.height.saturating_add(MAX_AMX_DEADLINE_WINDOW) >= global_height
            };
            if !fits_after_pruning(&self.held, keep) {
                return Err(rejected("too many held decisions"));
            }
            self.held.retain(keep);
            slot = self
                .held
                .partition_point(|held| held.decision.tx < decision.tx);
        }
        self.held
            .insert(slot, AmxHeldDecisionV1 { decision, height });
        Ok(AmxSettleOutcome::Held)
    }

    /// Apply a handoff proof of the global chain's instance (§11.7).
    ///
    /// # Errors
    /// The proof does not verify.
    pub fn handoff(&mut self, proof: &AmxHandoffProofV1) -> Result<AmxHandoffOutcome, AmxError> {
        let (outcome, evicted) = self.global.apply_handoff_retaining_evicted(proof)?;
        if let Some(context) = evicted.filter(|context| self.needs_decision_context(context)) {
            // DM35 restores the old two-epoch retention rule and strands this obligation.
            #[cfg(not(all(test, sumeragi_model_mutation = "DM35")))]
            self.decision_contexts.push(context);
            #[cfg(all(test, sumeragi_model_mutation = "DM35"))]
            drop(context);
        }
        if let Some(previous) = &self.global.previous {
            self.observe(previous.authorization.last_height);
        }
        Ok(outcome)
    }

    /// Raise the verified global height and drop the entries no valid `Prepare` can follow.
    fn observe(&mut self, height: u64) {
        self.global_height = self.global_height.max(height);
        let global_height = self.global_height;
        self.prepared
            .retain(|entry| entry.deadline >= global_height || unresolved_yes(entry));
        self.held
            .retain(|held| held.height.saturating_add(MAX_AMX_DEADLINE_WINDOW) >= global_height);
        self.prune_decision_contexts();
    }
}

// At the cap, the incoming proof must itself make space. Refuse malformed oversized
// tables and never mutate a row until proof validation and any host work succeed.
fn fits_after_pruning<T>(rows: &[T], keep: impl Fn(&T) -> bool) -> bool {
    rows.len() < MAX_AMX_PENDING
        || (rows.len() == MAX_AMX_PENDING
            && !cfg!(all(test, sumeragi_model_mutation = "DM61"))
            && rows.iter().any(|row| !keep(row)))
}

fn unresolved_yes(entry: &AmxPreparedEntryV1) -> bool {
    entry.settled.is_none() && matches!(entry.vote, AmxVoteV1::Yes(_))
}

fn requires_context(entry: &AmxPreparedEntryV1, context: &ValidatorEpochContextV1) -> bool {
    unresolved_yes(entry)
        && entry.begun_at <= context.authorization.last_height
        && context.authorization.first_height <= entry.deadline.saturating_add(1)
}

fn decision_context_filter(
    prepared: &[AmxPreparedEntryV1],
) -> impl FnMut(&ValidatorEpochContextV1) -> bool + '_ {
    let mut witness: Option<&AmxPreparedEntryV1> = None;
    move |context| {
        // One delayed Yes may cover successive epochs. Only reuse its original
        // entry while this immutable prepared slice is borrowed and it still overlaps.
        if witness.is_some_and(|entry| requires_context(entry, context)) {
            return true;
        }
        witness = prepared
            .iter()
            .find(|entry| requires_context(entry, context));
        witness.is_some()
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;
    use crate::sumeragi::epoch::tests::fixture;
    use crate::sumeragi_finality::CertifiedResultScope;

    #[test]
    fn decision_coverage_matches_each_authenticated_height_at_gaps_and_bounds() {
        let global =
            AmxForeignInstanceV1::new([1; 32], fixture(4), CertifiedResultScope::TairaGlobal)
                .unwrap();
        let mut state = AmxParticipantStateV1::new(DataSpaceId::new(1), global);
        state.prepared.push(AmxPreparedEntryV1 {
            tx: [1; 32],
            begun_at: 0,
            begun_time_ms: 1,
            deadline: 1,
            expires_at_ms: 2,
            vote: AmxVoteV1::Yes([2; 32]),
            settled: None,
        });

        // Five two-height archived epochs precede the four live heights. Test the
        // interval check after the caller's authority and epoch-order preflights.
        for base in [1, u64::MAX - 15] {
            let live_start = base + 10;
            let tip = base + 13;
            state.global.current.authorization.last_height = tip;
            for mask in 0_u32..32 {
                state.decision_contexts = (0_u32..5)
                    .filter(|epoch| mask & (1 << epoch) != 0)
                    .map(|epoch| {
                        let mut context = state.global.current.clone();
                        context.authorization.first_height = base + 2 * u64::from(epoch);
                        context.authorization.last_height = context.authorization.first_height + 1;
                        context
                    })
                    .collect();
                for begin in base - 1..=base + 14 {
                    for deadline in begin + 1..=base + 15 {
                        state.prepared[0].begun_at = begin;
                        state.prepared[0].deadline = deadline;
                        let end = deadline.saturating_add(1).min(tip);
                        let expected = begin <= tip
                            && (begin..=end).all(|h| {
                                h >= live_start
                                    || (h >= base && mask & (1 << ((h - base) / 2)) != 0)
                            });
                        assert_eq!(
                            state.covers_decision_intervals(live_start),
                            expected,
                            "base={base}, mask={mask:#07b}, begin={begin}, deadline={deadline}"
                        );
                    }
                }
            }
        }
        state.prepared[0].vote = AmxVoteV1::No;
        assert!(state.covers_decision_intervals(u64::MAX - 5));
        state.prepared[0].vote = AmxVoteV1::Yes([2; 32]);
        state.prepared[0].settled = Some(AmxOutcomeV1::Abort);
        assert!(state.covers_decision_intervals(u64::MAX - 5));
    }
}
