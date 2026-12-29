//! All Global AMX transitions stage funded generations before accepting any witness.
//! Selected runtime captures publish alongside the generation after the final fallible step.

use iroha_data_model::sumeragi_amx::{
    AmxBeginV1, AmxDecidedV1, AmxDecisionV1, AmxError, AmxGlobalEntryV1, AmxOutcomeV1,
    AmxRecordProofV1, AmxRecordV1, AmxRelayOutcome, AmxTransactionV1, AmxVoteV1, AmxYesV1,
    MAX_AMX_DEADLINE_WINDOW, MAX_AMX_PENDING, amx_max_time_window_ms,
};

use super::{
    AmxWriteError, Error, StateTransaction, WorldReadOnly, amx_error, native::Edit, project, write,
};
use crate::runtime::native_amx_capture;

pub(super) fn begin(
    tx: &mut StateTransaction<'_, '_>,
    transaction: &AmxTransactionV1,
    height: u64,
    time_ms: u64,
    cadence_ms: u64,
) -> Result<(), Error> {
    let budget = tx.pipeline_ivm_prepared_cache.execution_budget().clone();
    begin_with(tx, transaction, height, time_ms, cadence_ms, |record| {
        write(record, &budget)
    })
}

pub(super) fn begin_with(
    tx: &mut StateTransaction<'_, '_>,
    transaction: &AmxTransactionV1,
    height: u64,
    time_ms: u64,
    cadence_ms: u64,
    record: impl FnOnce(&AmxRecordV1) -> Result<(), AmxWriteError>,
) -> Result<(), Error> {
    // Validate the original transaction before planning an allocation from its leg count.
    let id = transaction.id().map_err(|error| amx_error(&error, tx))?;
    let mut participants = iroha_allocation::ChargedBuffer::new(
        transaction.legs.len(),
        tx.pipeline_ivm_prepared_cache.execution_budget(),
    )
    .map_err(|error| super::native::graph_error(&error.into(), tx))?;
    for leg in &transaction.legs {
        participants.push_reserved(leg.dataspace);
    }
    // Keep the sole temporary participant allocation inside a move-only owner.
    // Its only transition moves that same Vec from the entry into the Begin record.
    struct Funded<T> {
        value: T,
        charge: iroha_allocation::AllocationCharge,
    }
    #[allow(
        unsafe_code,
        reason = "move-only Begin staging drops the exact Vec before its backing charge"
    )]
    // SAFETY: the vector and original charge are immediately bound together below.
    // Nothing can mutate, grow or extract the backing through either borrowed view.
    let (participants, charge) = unsafe { participants.into_allocation_parts() };
    let entry = Funded {
        value: AmxGlobalEntryV1 {
            begin: AmxBeginV1 {
                tx: id,
                participants,
                deadline: transaction.deadline,
                expires_at_ms: transaction.expires_at_ms,
            },
            begun_at: height,
            begun_time_ms: time_ms,
            original_cadence_ms: cadence_ms,
            yes: Vec::new(),
            decided: None,
        },
        charge,
    };
    let capture = native_amx_capture::prepare_begin(tx, &entry.value)?;
    let begin = &entry.value.begin;
    let time_window = amx_max_time_window_ms(cadence_ms).map_err(|error| amx_error(&error, tx))?;
    let invalid = if begin.expires_at_ms <= time_ms || begin.expires_at_ms - time_ms > time_window {
        Some("the expiry is not within the admitted time window")
    } else if begin.deadline <= height || begin.deadline - height > MAX_AMX_DEADLINE_WINDOW {
        Some("the deadline is not within the admitted window")
    } else if begin
        .participants
        .iter()
        .any(|id| tx.world.sumeragi_amx().dataspace(*id).is_none())
    {
        Some("a participant dataspace is not registered")
    } else {
        None
    };
    if let Some(reason) = invalid {
        return Err(amx_error(&AmxError::State(reason), tx));
    }
    let slot = match tx
        .world
        .sumeragi_amx()
        .transactions
        .binary_search_by_key(&begin.tx, |entry| entry.begin.tx)
    {
        Ok(_) => {
            return Err(amx_error(
                &AmxError::State("the transaction was already begun"),
                tx,
            ));
        }
        Err(slot) => slot,
    };
    if tx.world.sumeragi_amx().transactions.len() >= MAX_AMX_PENDING {
        return Err(amx_error(
            &AmxError::State("too many pending transactions"),
            tx,
        ));
    }
    let next = project(tx, Edit::Begin(slot, &entry.value))?;
    let witness = Funded {
        value: AmxRecordV1::Begin(entry.value.begin),
        charge: entry.charge,
    };
    record(&witness.value).map_err(|error| error.into_instruction(tx))?;
    *tx.world.sumeragi_amx.get_mut() = next;
    capture.publish(&mut tx.world);
    Ok(())
}

pub(super) fn expire(
    tx: &mut StateTransaction<'_, '_>,
    transaction: [u8; 32],
    height: u64,
    time_ms: u64,
) -> Result<(), Error> {
    let budget = tx.pipeline_ivm_prepared_cache.execution_budget().clone();
    expire_with(tx, transaction, height, time_ms, |record| {
        write(record, &budget)
    })
}

pub(super) fn expire_with(
    tx: &mut StateTransaction<'_, '_>,
    transaction: [u8; 32],
    height: u64,
    time_ms: u64,
    record: impl FnOnce(&AmxRecordV1) -> Result<(), AmxWriteError>,
) -> Result<(), Error> {
    let completion = native_amx_capture::prepare_completion(
        tx,
        iroha_data_model::runtime::native_amx::NativeAmxKindV1::GlobalDecision,
        transaction,
    )?;
    let slot = tx
        .world
        .sumeragi_amx()
        .transactions
        .binary_search_by_key(&transaction, |entry| entry.begin.tx)
        .map_err(|_| amx_error(&AmxError::State("the expiry obligation is unknown"), tx))?;
    let entry = &tx.world.sumeragi_amx().transactions[slot];
    let invalid = if entry.decided.is_some() {
        Some("the expiry obligation is already decided")
    } else if !entry.begin.is_due(height, time_ms) {
        Some("the expiry obligation is not due")
    } else {
        None
    };
    if let Some(reason) = invalid {
        return Err(amx_error(&AmxError::State(reason), tx));
    }
    let decision = AmxDecisionV1 {
        tx: transaction,
        outcome: AmxOutcomeV1::Abort,
    };
    let next = project(
        tx,
        Edit::Update {
            index: slot,
            vote: None,
            decision: Some(AmxDecidedV1 {
                outcome: decision.outcome,
                height,
                time_ms,
            }),
        },
    )?;
    record(&AmxRecordV1::Decision(decision)).map_err(|error| error.into_instruction(tx))?;
    *tx.world.sumeragi_amx.get_mut() = next;
    completion.publish(&mut tx.world);
    Ok(())
}

pub(super) fn relay(
    tx: &mut StateTransaction<'_, '_>,
    proof: &AmxRecordProofV1,
    height: u64,
    time_ms: u64,
) -> Result<(), Error> {
    let budget = tx.pipeline_ivm_prepared_cache.execution_budget().clone();
    relay_with(tx, proof, height, time_ms, |record| write(record, &budget))
}

pub(super) fn relay_with(
    tx: &mut StateTransaction<'_, '_>,
    proof: &AmxRecordProofV1,
    height: u64,
    time_ms: u64,
    record: impl FnOnce(&AmxRecordV1) -> Result<(), AmxWriteError>,
) -> Result<(), Error> {
    let AmxRecordV1::Prepared(prepared) = &proof.record else {
        return Err(amx_error(
            &AmxError::Record("a relayed vote must be a Prepared record"),
            tx,
        ));
    };
    let Ok(index) = tx
        .world
        .sumeragi_amx()
        .transactions
        .binary_search_by_key(&prepared.tx, |entry| entry.begin.tx)
    else {
        return Ok(());
    };
    let entry = &tx.world.sumeragi_amx().transactions[index];
    if entry.decided.is_some() {
        return Ok(());
    }
    let completion = native_amx_capture::prepare_completion(
        tx,
        iroha_data_model::runtime::native_amx::NativeAmxKindV1::GlobalDecision,
        prepared.tx,
    )?;
    let entry = &tx.world.sumeragi_amx().transactions[index];
    if !entry.begin.has_participant(prepared.participant) {
        return Err(amx_error(
            &AmxError::State("the voter is not a participant"),
            tx,
        ));
    }
    let Err(slot) = entry
        .yes
        .binary_search_by_key(&prepared.participant, |yes| yes.participant)
    else {
        return Ok(());
    };
    let Some(registration) = tx.world.sumeragi_amx().dataspace(prepared.participant) else {
        return Err(amx_error(
            &AmxError::State("the voter is not registered"),
            tx,
        ));
    };
    registration
        .tracker
        .verify_record(proof)
        .map_err(|error| amx_error(&error, tx))?;
    let entry = &tx.world.sumeragi_amx().transactions[index];
    let (vote, outcome) = match prepared.vote {
        AmxVoteV1::No => (
            None,
            AmxRelayOutcome::Decided(AmxDecisionV1 {
                tx: prepared.tx,
                outcome: AmxOutcomeV1::Abort,
            }),
        ),
        AmxVoteV1::Yes(effects_hash) => {
            let outcome = if entry.yes.len() + 1 < entry.begin.participants.len()
                || entry.begin.is_due(height, time_ms)
            {
                AmxRelayOutcome::Voted
            } else {
                AmxRelayOutcome::Decided(AmxDecisionV1 {
                    tx: prepared.tx,
                    outcome: AmxOutcomeV1::Commit,
                })
            };
            (
                Some(AmxYesV1 {
                    participant: prepared.participant,
                    effects_hash,
                }),
                outcome,
            )
        }
    };
    let next = project(
        tx,
        Edit::Update {
            index,
            vote: vote.map(|vote| (slot, vote)),
            decision: match outcome {
                AmxRelayOutcome::Decided(decision) => Some(AmxDecidedV1 {
                    outcome: decision.outcome,
                    height,
                    time_ms,
                }),
                _ => None,
            },
        },
    )?;
    if let AmxRelayOutcome::Decided(decision) = outcome {
        record(&AmxRecordV1::Decision(decision)).map_err(|error| error.into_instruction(tx))?;
    }
    *tx.world.sumeragi_amx.get_mut() = next;
    if matches!(outcome, AmxRelayOutcome::Decided(_)) {
        completion.publish(&mut tx.world);
    }
    Ok(())
}
