//! Original signed transfer custody and observation-only recovery for SCCP commands.

use super::*;
use eyre::{WrapErr as _, ensure};
use iroha::client::PreparedTransactionPayload;
use iroha_data_model::transaction::{Executable, SignedTransaction};
use iroha_sccp_wallet::{
    flow::{SccpFlowActionV1, SccpFlowV1, drive_step_guarded, drive_step_with_rebroadcast},
    journal::{
        SccpEvidenceItemV1, SccpFlowIdV1, SccpFlowKindV1, SccpJournalOutcomeV1,
        SccpJournalRecordV1, SccpJournalRoot, SccpJournalStep, SccpStepOutcomeKindV1,
    },
};
use iroha_torii_shared::FeeQuoteResponse;
use iroha_version::codec::DecodeVersioned as _;
use norito::json::JsonSerialize;

/// Optional explicit id for an independently intended repetition of the same transfer.
#[derive(Debug, Default, clap::Args)]
pub struct FlowArgs {
    /// Stable 32-byte flow id. Reuse it after a crash; choose another only for a new transfer.
    #[arg(long)]
    pub flow_id: Option<String>,
    /// Reconcile first, then rebroadcast only identical retained signed bytes if still unknown.
    #[arg(long)]
    pub rebroadcast: bool,
    /// Prepare a new attempt only after the retained attempt has a terminal result.
    #[arg(long)]
    pub retry: bool,
}

pub(super) struct Flow {
    journal: SccpFlowV1,
    rebroadcast: bool,
    retry: bool,
    intent: [u8; 32],
}
impl std::ops::Deref for Flow {
    type Target = SccpFlowV1;
    fn deref(&self) -> &Self::Target {
        &self.journal
    }
}

/// Borrowed native authority and the original journal action selected for one flow step.
#[derive(Clone, Copy)]
pub struct FlowStep<'a> {
    pub(super) original: &'a origin::AuthenticatedOrigin,
    pub(super) flow: &'a Flow,
    pub(super) action: SccpFlowActionV1,
}

/// Label of the position of the TON event that a step caused, as other commands take it.
pub(super) const TON_EVENT: &str = "ton.effect.event";

pub(super) fn evidence(
    label: &str,
    value: &(impl JsonSerialize + ?Sized),
) -> Result<SccpEvidenceItemV1> {
    Ok(SccpEvidenceItemV1 {
        label: label.to_owned(),
        bytes: norito::json::to_vec(value)?,
    })
}

pub(super) fn intent(bytes: &[u8]) -> [u8; 32] {
    {
        use sha2::{Digest as _, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(b"SCCP_WALLET_INTENT_V1");
        hasher.update(bytes);
        hasher.finalize().into()
    }
}

pub(super) fn open<C: RunContext>(
    context: &mut C,
    kind: SccpFlowKindV1,
    args: &FlowArgs,
    default_id: [u8; 32],
) -> Result<Flow> {
    open_with_intent(context, kind, args, default_id, default_id)
}

/// Bind user intent independently from a newly discovered default operation folder.
pub(super) fn open_with_intent<C: RunContext>(
    context: &mut C,
    kind: SccpFlowKindV1,
    args: &FlowArgs,
    default_id: [u8; 32],
    semantic_intent: [u8; 32],
) -> Result<Flow> {
    let id = args
        .flow_id
        .as_deref()
        .map(parse_word)
        .transpose()?
        .unwrap_or(default_id);
    let root = SccpJournalRoot::open(&context.sccp_config()?.journal_dir)?;
    let flow = SccpFlowIdV1 { kind, id };
    let journal = root.network(&context.config().network_id)?.flow(&flow)?;
    context.println(format!(
        "SCCP flow {} (reuse --flow-id {} to recover)",
        flow.dir_name(),
        hex::encode(id)
    ))?;
    Ok(Flow {
        journal: SccpFlowV1::open(journal, *context.config().network_id.as_bytes())?,
        rebroadcast: args.rebroadcast,
        retry: args.retry,
        intent: semantic_intent,
    })
}

pub(super) fn bind_intent(items: &mut Vec<SccpEvidenceItemV1>, digest: [u8; 32]) {
    items.push(SccpEvidenceItemV1 {
        label: "sccp.intent.sha256".to_owned(),
        bytes: digest.to_vec(),
    });
}

pub(super) fn confirmed(outcome: Option<&SccpJournalOutcomeV1>) -> bool {
    matches!(
        outcome.map(|outcome| outcome.outcome),
        Some(SccpStepOutcomeKindV1::Confirmed | SccpStepOutcomeKindV1::Superseded)
    )
}

fn bind_flow(flow: &Flow, items: &mut Vec<SccpEvidenceItemV1>) {
    items.push(SccpEvidenceItemV1 {
        label: "sccp.flow.intent".to_owned(),
        bytes: flow.intent.to_vec(),
    });
}
pub(super) fn check_flow(flow: &Flow, step: &SccpJournalStep) -> Result<()> {
    check_intent(&step.record().evidence, &flow.intent)
}

fn check_intent(items: &[SccpEvidenceItemV1], intent: &[u8; 32]) -> Result<()> {
    ensure!(
        items
            .iter()
            .filter(|item| item.label == "sccp.flow.intent")
            .count()
            == 1
            && items
                .iter()
                .any(|item| item.label == "sccp.flow.intent" && item.bytes.as_slice() == intent),
        "flow id belongs to another original operation; recover with its original arguments"
    );
    Ok(())
}

/// A terminal outcome authorizes another attempt, never a different original intent.
fn check_action_intent(flow: &Flow, action: SccpFlowActionV1) -> Result<()> {
    if let Some(previous) = flow.latest(action)? {
        check_flow(flow, &previous)?;
    }
    Ok(())
}

/// Whether the step may be closed once its original can no longer be included, without proof
/// that it never was. Either it was never sent, or a second attempt has no second effect.
fn closes_when_lapsed(step: &SccpJournalStep) -> Result<bool> {
    Ok(step.record().action.repeats_safely() || !step.submission_recorded()?)
}

fn newer_prerequisite(previous: &[SccpEvidenceItemV1], offered: &[SccpEvidenceItemV1]) -> bool {
    let target = |items: &[SccpEvidenceItemV1]| {
        items
            .iter()
            .find(|item| item.label == "sccp.prerequisite.target")
            .and_then(|item| <[u8; 8]>::try_from(item.bytes.as_slice()).ok())
            .map(u64::from_be_bytes)
    };
    matches!((target(previous), target(offered)), (Some(a), Some(b)) if a > 0 && b > a)
}

pub(super) fn retry_allowed(
    flow: &Flow,
    action: SccpFlowActionV1,
    step: &SccpJournalStep,
) -> Result<bool> {
    if !flow.retry {
        return Ok(false);
    }
    let Some(outcome) = step.outcome()? else {
        return Ok(false);
    };
    Ok(outcome.outcome == SccpStepOutcomeKindV1::Failed
        || (action == SccpFlowActionV1::RetryRecovery
            && outcome.outcome == SccpStepOutcomeKindV1::Superseded)
        || (matches!(
            action,
            SccpFlowActionV1::SettleInbound | SccpFlowActionV1::SettleRefund
        ) && outcome.outcome == SccpStepOutcomeKindV1::Confirmed))
}

pub(super) fn needs_preparation(flow: &Flow, action: SccpFlowActionV1) -> Result<bool> {
    match flow.latest(action)? {
        None => Ok(true),
        Some(step) => {
            check_flow(flow, &step)?;
            retry_allowed(flow, action, &step)
        }
    }
}

fn original_transaction(
    context: &impl RunContext,
    record: &SccpJournalRecordV1,
) -> Result<SignedTransaction> {
    ensure!(
        record.chain == SccpNetworkV1::SoraTaira,
        "the pending step belongs to another chain"
    );
    let transaction = SignedTransaction::decode_all_versioned(&record.submission)?;
    transaction.verify_signature()?;
    ensure!(
        transaction.encode_wire_v1()? == record.submission
            && transaction.network_id() == Some(&context.config().network_id)
            && transaction.authority() == &context.config().account,
        "the original signed transaction differs from the configured network or authority"
    );
    Ok(transaction)
}

/// Quote and sign only an unprepared intent. All subsequent invocations use its original bytes.
pub(super) fn taira<C: RunContext>(
    context: &mut C,
    original: &origin::AuthenticatedOrigin,
    flow: &Flow,
    action: SccpFlowActionV1,
    instructions: Vec<InstructionBox>,
    items: Vec<SccpEvidenceItemV1>,
) -> Result<Option<SccpJournalOutcomeV1>> {
    let terms = Terms::default();
    taira_signed(context, original, flow, action, instructions, items, terms)
}

/// [`taira`] that prints what `announce` makes of the fee quote before a new transaction is
/// recorded and sent.
pub(super) fn taira_announced<C: RunContext>(
    context: &mut C,
    original: &origin::AuthenticatedOrigin,
    flow: &Flow,
    action: SccpFlowActionV1,
    instructions: Vec<InstructionBox>,
    items: Vec<SccpEvidenceItemV1>,
    announce: &dyn Fn(&FeeQuoteResponse) -> String,
) -> Result<Option<SccpJournalOutcomeV1>> {
    let terms = Terms {
        announce: Some(announce),
        ..Terms::default()
    };
    taira_signed(context, original, flow, action, instructions, items, terms)
}

/// [`taira`] whose new signature lets the transaction execute no later than `expiry_ms` (Unix
/// milliseconds), whatever TTL the client configures: the step's checks assumed inclusion by
/// then. A retained original keeps the lifetime it was signed with.
pub(super) fn taira_expiring<C: RunContext>(
    context: &mut C,
    original: &origin::AuthenticatedOrigin,
    flow: &Flow,
    action: SccpFlowActionV1,
    instructions: Vec<InstructionBox>,
    items: Vec<SccpEvidenceItemV1>,
    expiry_ms: u64,
) -> Result<Option<SccpJournalOutcomeV1>> {
    let terms = Terms {
        expiry_ms: Some(expiry_ms),
        ..Terms::default()
    };
    taira_signed(context, original, flow, action, instructions, items, terms)
}

/// What holds for a new signature only. A retained original keeps its own terms.
#[derive(Clone, Copy, Default)]
struct Terms<'a> {
    /// The latest time at which the transaction may execute, in Unix milliseconds.
    expiry_ms: Option<u64>,
    /// What to print once the fee is known, before anything is recorded or sent.
    announce: Option<&'a dyn Fn(&FeeQuoteResponse) -> String>,
}

/// Quote and sign one Taira transaction, its lifetime bounded by `expiry_ms` when given.
pub(super) fn quote_and_sign(
    client: &BlockingClient,
    executable: Executable,
    fee_payment: iroha_data_model::transaction::FeePaymentIntent,
    metadata: iroha_model_base::metadata::Metadata,
    expiry_ms: Option<u64>,
) -> Result<(SignedTransaction, FeeQuoteResponse)> {
    match expiry_ms {
        Some(expiry_ms) => crate::quote_and_sign_transaction_with_expiry(
            client,
            executable,
            fee_payment,
            metadata,
            expiry_ms,
        ),
        None => crate::quote_and_sign_transaction(client, executable, fee_payment, metadata),
    }
}

fn taira_signed<C: RunContext>(
    context: &mut C,
    original: &origin::AuthenticatedOrigin,
    flow: &Flow,
    action: SccpFlowActionV1,
    instructions: Vec<InstructionBox>,
    mut items: Vec<SccpEvidenceItemV1>,
    terms: Terms<'_>,
) -> Result<Option<SccpJournalOutcomeV1>> {
    ensure!(
        !context.input_instructions(),
        "SCCP flows reject additional stdin instructions"
    );
    if context.output_instructions() {
        context.finish(instructions)?;
        return Ok(None);
    }
    check_action_intent(flow, action)?;
    let instruction_wire = norito::json::to_vec(&instructions)?;
    let digest = intent(&instruction_wire);
    let previous = flow.find_intent(action, &digest)?;
    let previous = match previous {
        Some(step) if retry_allowed(flow, action, &step)? => None,
        other => other,
    };
    let step = if let Some(step) = previous {
        step
    } else {
        ensure!(
            flow.pending()?.is_none(),
            "recover the original pending flow step before preparing another"
        );
        let client = blocking(context)?;
        let (transaction, quote) = quote_and_sign(
            &client,
            Executable::from(instructions),
            context.transaction_fee_payment()?,
            context.transaction_metadata().cloned().unwrap_or_default(),
            terms.expiry_ms,
        )?;
        if let Some(announce) = terms.announce {
            context.println(announce(&quote))?;
        }
        bind_intent(&mut items, digest);
        bind_flow(flow, &mut items);
        items.push(evidence("taira.fee_quote", &quote)?);
        flow.prepare(
            action,
            SccpNetworkV1::SoraTaira,
            transaction.encode_wire_v1()?,
            items,
        )
        .wrap_err("nothing was sent, because the transaction could not be recorded first")?
    };
    check_flow(flow, &step)?;
    run_taira_step(context, original, &step, flow.rebroadcast, None)
}

/// Recover the exact original before fresh proof discovery, eligibility or signing.
/// Returns true whenever the action already has retained custody, even if still unresolved.
pub(super) fn recover_taira(
    context: &mut impl RunContext,
    original: &origin::AuthenticatedOrigin,
    flow: &Flow,
    action: SccpFlowActionV1,
) -> Result<bool> {
    let Some(step) = flow.latest(action)? else {
        return Ok(false);
    };
    check_flow(flow, &step)?;
    let outcome = run_taira_step(context, original, &step, flow.rebroadcast, None)?;
    if outcome.is_some() && retry_allowed(flow, action, &step)? {
        return Ok(false);
    }
    Ok(true)
}

/// Reconcile a retained prerequisite before a fresh proof can select another one. It also ends
/// when the light client of the cut stores what it brings although somebody else brought it.
pub(super) fn recover_advance(
    context: &mut impl RunContext,
    original: &origin::AuthenticatedOrigin,
    flow: &Flow,
) -> Result<bool> {
    let Some(step) = flow.pending()? else {
        return Ok(false);
    };
    if step.record().action != SccpFlowActionV1::Advance {
        return Ok(false);
    }
    check_flow(flow, &step)?;
    let client = blocking(context)?;
    let transaction = original_transaction(context, step.record())?;
    let stored = || catch_up::superseded(&client, original, &transaction);
    let outcome = run_taira_step(context, original, &step, flow.rebroadcast, Some(&stored))?;
    Ok(!confirmed(outcome.as_ref()) && !retry_allowed(flow, SccpFlowActionV1::Advance, &step)?)
}

/// Retain the final Core message state separately from transaction admission. A confirmed
/// settle instruction may have left a held or frozen claim pending and is not itself release.
pub(super) fn finish_message(
    context: &mut impl RunContext,
    original: &origin::AuthenticatedOrigin,
    flow: &Flow,
    message_id: &[u8; 32],
) -> Result<bool> {
    check_action_intent(flow, SccpFlowActionV1::ObserveComplete)?;
    let status = blocking(context)?.sccp().message(message_id)?;
    let observed_id = match &status {
        iroha_sccp::api::SccpMessageStatusV1::Inbound(view) => Some(&view.message_id),
        iroha_sccp::api::SccpMessageStatusV1::Outbound(view) => Some(&view.message_id),
        iroha_sccp::api::SccpMessageStatusV1::Unknown => None,
    };
    ensure!(
        observed_id.is_none_or(|id| id == message_id),
        "message status names another id"
    );
    context.print_data(&status)?;
    if !original.verify_message(message_id, &status)? {
        return Ok(false);
    }
    if let Some(step) = flow.pending()? {
        // An interrupted run retained the final status, but not yet as the step's outcome.
        // The status was verified again just now, against this run's cut.
        if step.record().action != SccpFlowActionV1::ObserveComplete {
            return Ok(false);
        }
        check_flow(flow, &step)?;
        complete_observation(&step, message_id)?;
        return Ok(true);
    }
    if flow.phase()? == iroha_sccp_wallet::flow::SccpFlowPhaseV1::Complete {
        return Ok(true);
    }
    let mut items = vec![
        evidence("taira.original_cut", &original.receipt_cut())?,
        evidence("taira.final_message_status", &status)?,
    ];
    bind_flow(flow, &mut items);
    let step = flow.prepare(
        SccpFlowActionV1::ObserveComplete,
        SccpNetworkV1::SoraTaira,
        Vec::new(),
        items,
    )?;
    complete_observation(&step, message_id)?;
    Ok(true)
}

/// Record the outcome of a retained final message status, with the evidence it was built from.
fn complete_observation(step: &SccpJournalStep, message_id: &[u8; 32]) -> Result<()> {
    step.complete(&SccpJournalOutcomeV1 {
        outcome: SccpStepOutcomeKindV1::Confirmed,
        transaction: message_id.to_vec(),
        evidence: step.record().evidence.clone(),
    })?;
    Ok(())
}

fn checked_outcome(outcome: Option<SccpJournalOutcomeV1>) -> Result<Option<SccpJournalOutcomeV1>> {
    if let Some(value) = &outcome {
        ensure!(
            norito::json::to_vec(value)?.len() as u64
                <= iroha_sccp_wallet::journal::MAX_RECORD_BYTES,
            "authenticated outcome exceeds durable journal bound; original remains pending"
        );
    }
    Ok(outcome)
}

/// Reconcile, then dispatch once `guard` accepts the first dispatch or an explicit rebroadcast,
/// and wait for the outcome until `hopeless` says that this call can no longer learn it. Waiting
/// never asks the guard again.
fn drive_and_wait(
    context: &impl RunContext,
    step: &SccpJournalStep,
    rebroadcast: bool,
    guard: impl FnOnce() -> Result<()>,
    observe: impl FnMut(&SccpJournalRecordV1) -> Result<Option<SccpJournalOutcomeV1>>,
    dispatch: impl FnMut(&[u8]) -> Result<()>,
    hopeless: impl Fn() -> bool,
) -> Result<Option<SccpJournalOutcomeV1>> {
    let config = context.sccp_config()?;
    let wait = Wait {
        timeout: config.confirmation_timeout,
        interval: config.poll_interval,
    };
    wait.drive(step, rebroadcast, guard, observe, dispatch, hopeless)
}

/// The transaction of a step was sent. A command that fails like this must not start again by
/// itself: only its user knows whether another attempt is wanted.
#[derive(Debug, thiserror::Error)]
#[error(
    "the transaction was sent, but its outcome could not be read; run the same command again to \
     resume"
)]
pub(super) struct Sent;

/// How long to wait for the outcome of a dispatched transaction, and how often to look.
#[derive(Clone, Copy)]
struct Wait {
    timeout: std::time::Duration,
    interval: std::time::Duration,
}

impl Wait {
    /// A failed observation stops the step only before the dispatch, when an unknown earlier
    /// outcome could be hidden. Afterwards nothing is left to refuse, so the wait goes on, and
    /// the last failure is reported if the outcome is still unknown at the end. It ends at once
    /// when the chain has passed the cut, because this call cannot read a newer one.
    fn drive(
        self,
        step: &SccpJournalStep,
        rebroadcast: bool,
        guard: impl FnOnce() -> Result<()>,
        mut observe: impl FnMut(&SccpJournalRecordV1) -> Result<Option<SccpJournalOutcomeV1>>,
        mut dispatch: impl FnMut(&[u8]) -> Result<()>,
        hopeless: impl Fn() -> bool,
    ) -> Result<Option<SccpJournalOutcomeV1>> {
        let started = std::time::Instant::now();
        let dispatched = std::cell::Cell::new(false);
        let cut_passed = std::cell::Cell::new(false);
        let mut failure = None;
        let mut observe = |record: &SccpJournalRecordV1| {
            failure = None;
            match observe(record).and_then(checked_outcome) {
                Err(error) if dispatched.get() => {
                    cut_passed.set(error.downcast_ref::<origin::CutPassed>().is_some());
                    failure = Some(error);
                    Ok(None)
                }
                answer => answer,
            }
        };
        let mut outcome = drive_step_guarded(step, rebroadcast, &mut observe, guard, |wire| {
            dispatch(wire)?;
            dispatched.set(true);
            Ok(())
        })?;
        // Without a dispatch, this step was already sent and has just been reconciled.
        dispatched.set(true);
        while outcome.is_none() && !cut_passed.get() && !hopeless() {
            let Some(remaining) = self.timeout.checked_sub(started.elapsed()) else {
                break;
            };
            std::thread::sleep(self.interval.min(remaining));
            // The original dispatch marker already exists. Waiting never rebroadcasts, signs,
            // advances a nonce or classifies a missing receipt as a failed transaction.
            outcome = drive_step_with_rebroadcast(step, false, &mut observe, |_| {
                Err(eyre!(
                    "a waiting step unexpectedly lost its durable submission marker"
                ))
            })?;
        }
        match (outcome, failure) {
            (None, Some(error)) => Err(error.wrap_err(Sent)),
            (outcome, _) => Ok(outcome),
        }
    }
}

/// What a step has come to by what the node tells about its transaction. `superseded` says
/// whether the chain has the effect without it. That is not asked when the receipt confirms the
/// transaction, or when only a newer cut can prove it.
fn concluded(
    observation: native_receipt::Observation,
    superseded: impl FnOnce() -> Result<Option<SccpJournalOutcomeV1>>,
) -> Result<Option<SccpJournalOutcomeV1>> {
    use native_receipt::Observation;
    Ok(match observation {
        Observation::Proven(outcome) if confirmed(Some(&outcome)) => Some(outcome),
        Observation::Proven(failed) => superseded()?.or(Some(failed)),
        Observation::AboveCut(_) => None,
        Observation::Unknown => superseded()?,
    })
}

/// Reconcile a retained Taira transaction, or send it if it never was. `superseded` is asked at
/// most once, because the cut of this call does not change.
fn run_taira_step(
    context: &mut impl RunContext,
    original: &origin::AuthenticatedOrigin,
    step: &SccpJournalStep,
    rebroadcast: bool,
    mut superseded: Option<&dyn Fn() -> Result<Option<SccpJournalOutcomeV1>>>,
) -> Result<Option<SccpJournalOutcomeV1>> {
    let transaction = original_transaction(context, step.record())?;
    let deadline = std::time::Instant::now()
        .checked_add(context.sccp_config()?.confirmation_timeout)
        .ok_or_else(|| eyre!("native confirmation deadline overflows"))?;
    let native = context
        .client_from_config()?
        .with_request_deadline(deadline);
    let client = BlockingClient::from_client(native.clone())?;
    let prepared = PreparedTransactionPayload::from_transaction(&transaction);
    ensure!(
        prepared.as_bytes() == step.record().submission,
        "SDK wire differs from the durable original"
    );
    let above_cut = std::cell::Cell::new(None);
    let outcome = drive_and_wait(
        context,
        step,
        rebroadcast,
        || {
            require_live(
                &transaction,
                original.source_verification_time_ms(super::wall_clock_ms()),
            )
        },
        |_| {
            let observation = native_receipt::observe(
                &native,
                original,
                &transaction,
                closes_when_lapsed(step)?,
            )?;
            above_cut.set(match &observation {
                native_receipt::Observation::AboveCut(height) => Some(height.get()),
                _ => None,
            });
            concluded(observation, || {
                superseded
                    .take()
                    .map_or(Ok(None), |superseded| superseded())
            })
        },
        |_| {
            let sent = client.submit_prepared_transaction_payload(&prepared);
            let hash = if step.record().action == SccpFlowActionV1::Advance {
                sent.wrap_err(catch_up::NOT_TAKEN)?
            } else {
                sent?
            };
            ensure!(
                hash == transaction.hash(),
                "submission returned a different transaction hash"
            );
            Ok(())
        },
        || above_cut.get().is_some(),
    )?;
    if outcome.is_none()
        && let Some(height) = above_cut.get()
    {
        context.println(newer_cut_hint(height, original.height()))?;
    }
    print_outcome(context, step, outcome.as_ref(), transaction.hash().as_ref())?;
    Ok(outcome)
}

/// Refuse to send a transaction that can no longer execute.
///
/// The dispatch marker is written before the bytes leave. A transfer marked as sent closes only
/// with proof of its effect, so marking an expired one would leave it open for good.
fn require_live(transaction: &SignedTransaction, now_ms: u64) -> Result<()> {
    ensure!(
        native_receipt::expiry_ms(transaction)?.is_none_or(|expiry_ms| now_ms < expiry_ms),
        "the signed transaction has expired and can no longer execute; run the command again \
         without --rebroadcast, at a finalized Taira height after the expiry, to reconcile it. A \
         step that was never sent then fails, and --retry signs a new attempt"
    );
    Ok(())
}

fn print_outcome(
    context: &mut impl RunContext,
    step: &SccpJournalStep,
    outcome: Option<&SccpJournalOutcomeV1>,
    hash: &[u8],
) -> Result<()> {
    let kind = outcome.map(|outcome| outcome.outcome);
    context.print_data(&norito::json!({
        "transaction": (hex::encode(hash)),
        "event": (ton_event(outcome)?),
        "state": (match kind {
            Some(SccpStepOutcomeKindV1::Confirmed) => "confirmed",
            Some(SccpStepOutcomeKindV1::Failed) => "failed",
            Some(SccpStepOutcomeKindV1::Superseded) => "superseded",
            None => "awaiting_reconciliation",
        }),
        "recovery": (recovery_hint(step.record().action, kind)),
    }))
}

/// The retained position of the TON event that ended a step, for `claim` or `refund`.
fn ton_event(outcome: Option<&SccpJournalOutcomeV1>) -> Result<norito::json::Value> {
    outcome
        .and_then(|outcome| outcome.evidence.iter().find(|item| item.label == TON_EVENT))
        .map_or(Ok(norito::json::Value::Null), |item| {
            Ok(norito::json::from_slice(&item.bytes)?)
        })
}

/// How to finish a transaction that the selected cut is too old to prove.
fn newer_cut_hint(reported: u64, selected: u64) -> String {
    format!(
        "The node reports the transaction in block {reported}, after the selected cut {selected}. \
         Run the same command again with a cut at block {reported} or later to prove the result."
    )
}

/// What the operator can do next.
const fn recovery_hint(
    action: SccpFlowActionV1,
    outcome: Option<SccpStepOutcomeKindV1>,
) -> &'static str {
    match outcome {
        // A settlement that finds the message held or deferred only records why it waits.
        Some(SccpStepOutcomeKindV1::Confirmed)
            if matches!(
                action,
                SccpFlowActionV1::SettleInbound | SccpFlowActionV1::SettleRefund
            ) =>
        {
            "none needed once the message is released or refunded; if its status still names a reason to wait, run the same command with --retry after that has cleared"
        }
        Some(SccpStepOutcomeKindV1::Confirmed | SccpStepOutcomeKindV1::Superseded)
            if matches!(action, SccpFlowActionV1::Advance) =>
        {
            "none needed for this advance of Taira's light client; the claim or the refund that needs it is a step of its own, and the command goes on with that"
        }
        Some(SccpStepOutcomeKindV1::Confirmed | SccpStepOutcomeKindV1::Superseded) => {
            "none needed; the same flow id returns this result"
        }
        Some(SccpStepOutcomeKindV1::Failed) => {
            "run the same command with --retry to sign a new attempt"
        }
        None if action.repeats_safely() => {
            "reuse the same flow id; --rebroadcast permits only identical original bytes after reconciliation"
        }
        None => {
            "reuse the same flow id; --rebroadcast permits only identical original bytes after reconciliation. A new --flow-id is a second transfer: use one only if you accept that both may complete"
        }
    }
}

/// Retain a verified EVM call before signing/broadcasting and recover its exact receipt.
pub(super) fn evm<C: RunContext>(
    context: &mut C,
    selected: FlowStep<'_>,
    network: SccpNetworkV1,
    destination: &super::evm::EvmDestination,
    key_file: &std::path::Path,
    calldata: Vec<u8>,
    items: Vec<SccpEvidenceItemV1>,
) -> Result<Option<SccpJournalOutcomeV1>> {
    evm_call(
        context,
        selected,
        network,
        &destination.transport(),
        key_file,
        calldata,
        items,
    )
}

/// Journal one verified call target, including the fixed deterministic deployment proxy.
#[expect(
    clippy::needless_pass_by_value,
    reason = "owned call bytes remain live through reconciliation and journal-step teardown"
)]
pub(super) fn evm_call<C: RunContext>(
    context: &mut C,
    selected: FlowStep<'_>,
    network: SccpNetworkV1,
    destination: &super::evm::EvmTransport<'_>,
    key_file: &std::path::Path,
    calldata: Vec<u8>,
    mut items: Vec<SccpEvidenceItemV1>,
) -> Result<Option<SccpJournalOutcomeV1>> {
    let FlowStep {
        original,
        flow,
        action,
    } = selected;
    check_action_intent(flow, action)?;
    let digest = intent(&calldata);
    let previous = flow.find_intent(action, &digest)?;
    let previous = match previous {
        Some(step) if retry_allowed(flow, action, &step)? => None,
        other => other,
    };
    let step = if let Some(step) = previous {
        step
    } else {
        ensure!(
            flow.pending()?.is_none(),
            "recover the original pending step before preparing another"
        );
        let key = super::evm::load_key(key_file)?;
        let raw = destination.prepare(&key, calldata.clone())?;
        bind_intent(&mut items, digest);
        bind_flow(flow, &mut items);
        flow.prepare(action, network, raw, items)?
    };
    ensure!(
        step.record().chain == network,
        "the retained call belongs to another network"
    );
    destination.retained_hash(&step.record().submission, &calldata)?;
    run_evm_step(context, original, flow, &step, destination, || Ok(()))
}

/// Reconcile retained bytes before requesting a fresh bundle that may now be stale.
pub(super) fn recover_evm(
    context: &mut impl RunContext,
    original: &origin::AuthenticatedOrigin,
    flow: &Flow,
    action: SccpFlowActionV1,
    destination: &super::evm::EvmDestination,
) -> Result<bool> {
    recover_evm_call(context, original, flow, action, &destination.transport())
}

/// [`recover_evm`] for a burn: a retained transaction that an earlier run journaled is
/// dispatched for the first time, or rebroadcast, only after `guard` accepts it again. The
/// guard is refusal-only; the retained evidence and signed bytes stay those of the original.
pub(super) fn recover_evm_guarded(
    context: &mut impl RunContext,
    original: &origin::AuthenticatedOrigin,
    flow: &Flow,
    action: SccpFlowActionV1,
    destination: &super::evm::EvmDestination,
    guard: impl FnOnce() -> Result<()>,
) -> Result<bool> {
    recover_evm_step(
        context,
        original,
        flow,
        action,
        &destination.transport(),
        guard,
    )
}

pub(super) fn recover_evm_call(
    context: &mut impl RunContext,
    original: &origin::AuthenticatedOrigin,
    flow: &Flow,
    action: SccpFlowActionV1,
    destination: &super::evm::EvmTransport<'_>,
) -> Result<bool> {
    recover_evm_step(context, original, flow, action, destination, || Ok(()))
}

fn recover_evm_step(
    context: &mut impl RunContext,
    original: &origin::AuthenticatedOrigin,
    flow: &Flow,
    action: SccpFlowActionV1,
    destination: &super::evm::EvmTransport<'_>,
    guard: impl FnOnce() -> Result<()>,
) -> Result<bool> {
    let Some(step) = flow.latest(action)? else {
        return Ok(false);
    };
    let outcome = run_evm_step(context, original, flow, &step, destination, guard)?;
    if outcome.is_some()
        && (action == SccpFlowActionV1::Checkpoint || retry_allowed(flow, action, &step)?)
    {
        return Ok(false);
    }
    Ok(true)
}

fn run_evm_step(
    context: &mut impl RunContext,
    original: &origin::AuthenticatedOrigin,
    flow: &Flow,
    step: &SccpJournalStep,
    destination: &super::evm::EvmTransport<'_>,
    guard: impl FnOnce() -> Result<()>,
) -> Result<Option<SccpJournalOutcomeV1>> {
    check_flow(flow, step)?;
    let signed = iroha_sccp_wallet::pure::evm::SignedEip1559V1::decode(&step.record().submission)
        .map_err(|error| eyre!("original EVM envelope: {error:?}"))?;
    let hash = destination.retained_hash(&step.record().submission, &signed.transaction.data)?;
    let (receipt_deadline, _receipt_budget) =
        destination.receipt_budget(context.sccp_config()?.confirmation_timeout)?;
    let outcome = drive_and_wait(
        context,
        step,
        flow.rebroadcast,
        guard,
        |_| {
            let Some((receipt, mut proof_items)) =
                destination.receipt(&blocking(context)?, original, &step.record().submission)?
            else {
                return if closes_when_lapsed(step)? {
                    destination.lapsed(&signed)
                } else {
                    Ok(None)
                };
            };
            ensure!(
                receipt.transaction_hash == hash,
                "receipt differs from the original transaction hash"
            );
            let kind = if receipt.status == 1 {
                SccpStepOutcomeKindV1::Confirmed
            } else {
                SccpStepOutcomeKindV1::Failed
            };
            if kind == SccpStepOutcomeKindV1::Confirmed
                && step.record().action == SccpFlowActionV1::Finalize
            {
                let original = step
                    .record()
                    .evidence
                    .iter()
                    .find(|item| item.label == "taira.verified_message_bundle")
                    .ok_or_else(|| eyre!("original finalize lacks its retained message proof"))?;
                let bundle = norito::json::from_slice(&original.bytes)?;
                proof_items.extend(destination.confirm_finalized(&receipt, &bundle)?);
            }
            let locator = norito::json!({"transaction_hash": (hex::encode(hash)), "block_hash": (hex::encode(receipt.block_hash)), "block_number": (receipt.block_number), "transaction_index": (receipt.transaction_index)});
            checked_outcome(Some(SccpJournalOutcomeV1 {
                outcome: kind,
                transaction: hash.to_vec(),
                evidence: {
                    proof_items.extend([
                        SccpEvidenceItemV1 {
                            label: "evm.receipt.rlp".to_owned(),
                            bytes: receipt.rlp().to_vec(),
                        },
                        evidence("evm.receipt.locator", &locator)?,
                    ]);
                    proof_items
                },
            }))
            .and_then(|outcome| {
                destination.require_receipt_deadline(receipt_deadline)?;
                Ok(outcome)
            })
        },
        |raw| {
            ensure!(
                destination.broadcast(raw)? == hash,
                "broadcast returned another transaction hash"
            );
            Ok(())
        },
        || false,
    )?;
    print_outcome(context, step, outcome.as_ref(), &hash)?;
    Ok(outcome)
}

/// What the finalized destination shows of the effect of a TON step.
#[derive(Debug)]
pub(super) enum TonEffect {
    /// The effect, with its evidence.
    Applied(Vec<SccpEvidenceItemV1>),
    /// No effect, and nothing under way that could still have one.
    Absent,
    /// No effect yet, but one may still follow, for this reason.
    Open(String),
}

impl From<Option<Vec<SccpEvidenceItemV1>>> for TonEffect {
    fn from(evidence: Option<Vec<SccpEvidenceItemV1>>) -> Self {
        evidence.map_or(Self::Absent, Self::Applied)
    }
}

/// Prepare one TON wallet envelope only after retaining its verified source evidence.
pub(super) fn ton<E: Into<TonEffect>>(
    context: &mut impl RunContext,
    selected: FlowStep<'_>,
    lite: &iroha_sccp_rpc::ton::LiteClient,
    items: Vec<SccpEvidenceItemV1>,
    prepare: impl FnOnce(&mut Vec<SccpEvidenceItemV1>) -> Result<Vec<u8>>,
    observe: impl FnMut(&SccpJournalStep) -> Result<E>,
) -> Result<Option<SccpJournalOutcomeV1>> {
    ton_observed(
        context,
        selected,
        lite,
        items,
        prepare,
        observe,
        SccpStepOutcomeKindV1::Confirmed,
    )
}

/// [`ton`] for a burn: `prepare` runs the guard before a new envelope is signed, and an envelope
/// that an earlier run retained is dispatched for the first time, or rebroadcast, only after
/// `guard` accepts it again. The guard is refusal-only; the retained evidence stays the original's.
pub(super) fn ton_guarded<E: Into<TonEffect>>(
    context: &mut impl RunContext,
    selected: FlowStep<'_>,
    lite: &iroha_sccp_rpc::ton::LiteClient,
    items: Vec<SccpEvidenceItemV1>,
    prepare: impl FnOnce(&mut Vec<SccpEvidenceItemV1>) -> Result<Vec<u8>>,
    observe: impl FnMut(&SccpJournalStep) -> Result<E>,
    guard: impl FnOnce() -> Result<()>,
) -> Result<Option<SccpJournalOutcomeV1>> {
    ton_step(
        context,
        selected,
        lite,
        items,
        prepare,
        observe,
        SccpStepOutcomeKindV1::Confirmed,
        guard,
    )
}

/// Maintenance progress can supersede the need to retry; it does not prove mint/burn completion.
pub(super) fn ton_observed<E: Into<TonEffect>>(
    context: &mut impl RunContext,
    selected: FlowStep<'_>,
    lite: &iroha_sccp_rpc::ton::LiteClient,
    items: Vec<SccpEvidenceItemV1>,
    prepare: impl FnOnce(&mut Vec<SccpEvidenceItemV1>) -> Result<Vec<u8>>,
    observe: impl FnMut(&SccpJournalStep) -> Result<E>,
    kind: SccpStepOutcomeKindV1,
) -> Result<Option<SccpJournalOutcomeV1>> {
    ton_step(
        context,
        selected,
        lite,
        items,
        prepare,
        observe,
        kind,
        || Ok(()),
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "one TON step owns its original custody, discovery, outcome kind and dispatch guard"
)]
fn ton_step<E: Into<TonEffect>>(
    context: &mut impl RunContext,
    selected: FlowStep<'_>,
    lite: &iroha_sccp_rpc::ton::LiteClient,
    items: Vec<SccpEvidenceItemV1>,
    prepare: impl FnOnce(&mut Vec<SccpEvidenceItemV1>) -> Result<Vec<u8>>,
    mut observe: impl FnMut(&SccpJournalStep) -> Result<E>,
    kind: SccpStepOutcomeKindV1,
    guard: impl FnOnce() -> Result<()>,
) -> Result<Option<SccpJournalOutcomeV1>> {
    let FlowStep {
        original,
        flow,
        action,
    } = selected;
    check_action_intent(flow, action)?;
    let previous = flow.latest(action)?;
    let previous = match previous {
        Some(step)
            if (action == SccpFlowActionV1::Checkpoint && step.outcome()?.is_some())
                || (action == SccpFlowActionV1::Control
                    && confirmed(step.outcome()?.as_ref())
                    && newer_prerequisite(&step.record().evidence, &items))
                || retry_allowed(flow, action, &step)? =>
        {
            None
        }
        other => other,
    };
    // An envelope prepared by this run already passed the checks of `prepare`.
    let (step, retained) = if let Some(step) = previous {
        (step, true)
    } else {
        (
            prepare_ton_original(flow, lite.network(), action, items, prepare)?,
            false,
        )
    };
    check_flow(flow, &step)?;
    ensure!(
        step.record().chain == lite.network(),
        "original step belongs to a different network"
    );
    let hash = iroha_sccp::ton_boc_single_root_hash_v1(&step.record().submission)
        .ok_or_else(|| eyre!("original TON envelope is not a single-root BoC"))?;
    let deadline_ms = 1_000
        * u64::from(
            iroha_sccp_wallet::pure::ton::wallet_v5_envelope(&step.record().submission)?
                .valid_until,
        );
    let _confirmation_budget = lite
        .budget()
        .start(context.sccp_config()?.confirmation_timeout);
    let open = std::cell::RefCell::new(None);
    let outcome = drive_and_wait(
        context,
        &step,
        flow.rebroadcast,
        || {
            // Without the marker of a dispatch, the wallet's own state can still close the step.
            let not_expired = || -> Result<()> {
                ensure!(
                    super::wall_clock_ms() < deadline_ms,
                    "the retained TON message expired; run the same command again without \
                     --rebroadcast until its wallet state is proven"
                );
                Ok(())
            };
            not_expired()?;
            if retained {
                guard()?;
                // On a busy node the guard can take longer than the message lives.
                not_expired()?;
            }
            Ok(())
        },
        |_| {
            let expired = super::wall_clock_ms() >= deadline_ms;
            let effect = observe(&step)?.into();
            open.replace(match &effect {
                TonEffect::Open(reason) => Some(reason.clone()),
                _ => None,
            });
            if !expired && !matches!(effect, TonEffect::Applied(_)) {
                return Ok(None);
            }
            ton_outcome(effect, kind, hash, closes_when_lapsed(&step)?, || {
                super::ton::wallet_retirement(
                    &blocking(context)?,
                    original,
                    lite,
                    &step.record().submission,
                )
            })
        },
        |bytes| {
            ensure!(
                super::ton::broadcast(lite, bytes)? == hash,
                "TON original root changed"
            );
            Ok(())
        },
        || false,
    )?;
    print_outcome(context, &step, outcome.as_ref(), &hash)?;
    if outcome.is_none() && deadline_ms <= super::wall_clock_ms() {
        context.println(
            "The TON wallet message expired and its outcome is still unknown. If the wallet \
             never accepted it, the step fails once a finalized wallet state proves that. If \
             the wallet did accept it, only its effect closes a burn.",
        )?;
        if let Some(reason) = open.into_inner() {
            context.println(format!("The step stays open: {reason}"))?;
        }
    }
    Ok(outcome)
}

fn prepare_ton_original(
    flow: &Flow,
    network: SccpNetworkV1,
    action: SccpFlowActionV1,
    mut items: Vec<SccpEvidenceItemV1>,
    prepare: impl FnOnce(&mut Vec<SccpEvidenceItemV1>) -> Result<Vec<u8>>,
) -> Result<SccpJournalStep> {
    ensure!(
        flow.pending()?.is_none(),
        "recover the original pending step first"
    );
    let submission = prepare(&mut items)?;
    bind_flow(flow, &mut items);
    Ok(flow.prepare(action, network, submission, items)?)
}

/// Decide a TON step from its effect, if one was found, and the finalized state of the wallet
/// that signed it.
///
/// Another relayer's effect does not end an original envelope that the wallet can still accept.
/// It counts once the sequence is used or the envelope's deadline has passed. Without an effect
/// the step fails if the wallet can never accept the envelope again. If the wallet did accept
/// it, or another message with its sequence, only a step that `closes_when_lapsed` fails, and
/// not before a delivery between the contracts is implausible or while an effect may still
/// follow.
pub(super) fn ton_outcome(
    effect: TonEffect,
    kind: SccpStepOutcomeKindV1,
    hash: [u8; 32],
    closes_when_lapsed: bool,
    observe_retirement: impl FnOnce() -> Result<Option<super::ton::WalletRetirement>>,
) -> Result<Option<SccpJournalOutcomeV1>> {
    let Some(retirement) = observe_retirement()? else {
        return Ok(None);
    };
    let (kind, mut evidence) = match effect {
        TonEffect::Applied(evidence) if retirement.retired() || retirement.lapsed() => {
            (kind, evidence)
        }
        // Another message caused whatever is still open.
        TonEffect::Absent | TonEffect::Open(_) if retirement.lapsed() => {
            (SccpStepOutcomeKindV1::Failed, Vec::new())
        }
        TonEffect::Absent if closes_when_lapsed && retirement.delivered() => {
            (SccpStepOutcomeKindV1::Failed, Vec::new())
        }
        _ => return Ok(None),
    };
    evidence.push(self::evidence(
        "ton.original_wallet_retirement",
        &retirement,
    )?);
    Ok(Some(SccpJournalOutcomeV1 {
        outcome: kind,
        transaction: hash.to_vec(),
        evidence,
    }))
}

/// A retained step of a new test flow, for tests of discovery hints.
#[cfg(test)]
pub(super) fn test_step(prefix: &str) -> (tempfile::TempDir, SccpJournalStep) {
    let (dir, flow) = tests::test_flow(prefix);
    let step = prepare_ton_original(
        &flow,
        SccpNetworkV1::TonMainnet,
        SccpFlowActionV1::Burn,
        Vec::new(),
        |_| Ok(vec![1, 2, 3]),
    )
    .unwrap();
    (dir, step)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authenticated_outcome_must_fit_the_reopenable_journal_bound() {
        let mut outcome = SccpJournalOutcomeV1 {
            outcome: SccpStepOutcomeKindV1::Confirmed,
            transaction: vec![1; 32],
            evidence: vec![SccpEvidenceItemV1 {
                label: "proof".into(),
                bytes: Vec::new(),
            }],
        };
        let maximum = usize::try_from(iroha_sccp_wallet::journal::MAX_RECORD_BYTES)
            .expect("bounded journal records fit usize");
        let mut low = 0;
        let mut high = maximum;
        while low + 1 < high {
            let middle = usize::midpoint(low, high);
            outcome.evidence[0].bytes.resize(middle, 0);
            if norito::json::to_vec(&outcome).unwrap().len() <= maximum {
                low = middle;
            } else {
                high = middle;
            }
        }
        outcome.evidence[0].bytes.resize(low, 0);
        assert!(checked_outcome(Some(outcome.clone())).is_ok());
        outcome.evidence[0].bytes.resize(high, 0);
        assert!(checked_outcome(Some(outcome)).is_err());
        assert!(checked_outcome(None).unwrap().is_none());
    }

    pub(in crate::sccp) fn test_flow(prefix: &str) -> (tempfile::TempDir, Flow) {
        test_flow_of(SccpFlowKindV1::Inbound, prefix)
    }

    fn test_flow_of(kind: SccpFlowKindV1, prefix: &str) -> (tempfile::TempDir, Flow) {
        let base =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/sccp-continuation");
        std::fs::create_dir_all(&base).unwrap();
        // Private-directory custody admits only normal path components.
        let base = base.canonicalize().unwrap();
        let dir = tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(base)
            .unwrap();
        let network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed([12; 32])),
        );
        let flow = Flow {
            journal: SccpFlowV1::open(
                SccpJournalRoot::open(&dir.path().join("journal"))
                    .unwrap()
                    .network(&network)
                    .unwrap()
                    .flow(&SccpFlowIdV1 { kind, id: [11; 32] })
                    .unwrap(),
                *network.as_bytes(),
            )
            .unwrap(),
            rebroadcast: false,
            retry: false,
            intent: [11; 32],
        };
        (dir, flow)
    }

    #[test]
    fn ton_preparation_retains_burn_preflight_before_any_dispatch_and_recovery() {
        let (_dir, flow) = test_flow("ton-preflight-");
        let preflight = evidence(
            "taira.original_burn_preflight",
            &norito::json!({"generation": 7}),
        )
        .unwrap();
        assert!(
            prepare_ton_original(
                &flow,
                SccpNetworkV1::TonMainnet,
                SccpFlowActionV1::Burn,
                Vec::new(),
                |_| { Err(eyre!("stale original light client")) }
            )
            .is_err()
        );
        assert!(flow.latest(SccpFlowActionV1::Burn).unwrap().is_none());
        let step = prepare_ton_original(
            &flow,
            SccpNetworkV1::TonMainnet,
            SccpFlowActionV1::Burn,
            vec![evidence("verified.burn_intent", &norito::json!({"amount": "15"})).unwrap()],
            |items| {
                items.push(preflight.clone());
                Ok(vec![1, 2, 3])
            },
        )
        .unwrap();
        let original = step.record().clone();
        assert!(original.evidence.contains(&preflight));
        assert!(!step.submission_recorded().unwrap());
        check_flow(&flow, &step).unwrap();
        step.begin_submission().unwrap();
        drop(step);
        assert!(
            prepare_ton_original(
                &flow,
                SccpNetworkV1::TonMainnet,
                SccpFlowActionV1::Burn,
                Vec::new(),
                |_| { panic!("recovery cannot refresh preflight or sign replacement bytes") }
            )
            .is_err()
        );
        let retained = flow.latest(SccpFlowActionV1::Burn).unwrap().unwrap();
        assert_eq!(retained.record(), &original);
        assert!(!retained.begin_submission().unwrap());
    }

    #[test]
    fn a_lapsed_step_closes_unless_a_repeat_could_transfer_twice() {
        let (_dir, flow) = test_flow("lapsed-");
        for (action, network, sent_closes) in [
            (SccpFlowActionV1::Advance, SccpNetworkV1::SoraTaira, true),
            (SccpFlowActionV1::Burn, SccpNetworkV1::TonMainnet, false),
        ] {
            let step =
                prepare_ton_original(&flow, network, action, Vec::new(), |_| Ok(vec![1])).unwrap();
            // Nothing was sent, so nothing can have happened.
            assert!(closes_when_lapsed(&step).unwrap(), "{action:?}");
            step.begin_submission().unwrap();
            assert_eq!(
                closes_when_lapsed(&step).unwrap(),
                sent_closes,
                "{action:?}"
            );
            let unknown = recovery_hint(action, None);
            assert_eq!(unknown.contains("second transfer"), !sent_closes);
            assert!(recovery_hint(action, Some(SccpStepOutcomeKindV1::Failed)).contains("--retry"));
            // Only a settlement can be confirmed and still leave the message waiting.
            assert_eq!(
                recovery_hint(action, Some(SccpStepOutcomeKindV1::Confirmed)).contains("--retry"),
                matches!(
                    action,
                    SccpFlowActionV1::SettleInbound | SccpFlowActionV1::SettleRefund
                )
            );
            // An advance only prepares a claim or a refund, so its end is not theirs.
            assert_eq!(
                recovery_hint(action, Some(SccpStepOutcomeKindV1::Confirmed))
                    .contains("the claim or the refund that needs it is a step of its own"),
                action == SccpFlowActionV1::Advance
            );
            step.complete(&SccpJournalOutcomeV1 {
                outcome: SccpStepOutcomeKindV1::Failed,
                transaction: vec![1; 32],
                evidence: vec![evidence("lapsed", &norito::json!({"nonce": 1})).unwrap()],
            })
            .unwrap();
        }
    }

    #[test]
    fn an_expired_transaction_is_refused_before_it_is_marked_as_sent() {
        // A transfer: once it is marked as sent, only proof closes it.
        let (_dir, step) = test_step("expired-");
        let signer = iroha_crypto::KeyPair::random();
        let transaction = {
            let mut builder = iroha_data_model::transaction::TransactionBuilder::new(
                iroha_data_model::NetworkId::from_genesis_hash(
                    iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed(
                        [12; 32],
                    )),
                ),
                iroha_data_model::account::AccountId::new(signer.public_key().clone()),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions(core::iter::empty::<InstructionBox>());
            builder.set_creation_time(std::time::Duration::from_millis(10_000));
            builder.set_ttl(std::time::Duration::from_millis(1_000));
            builder.sign(signer.private_key())
        };
        assert!(require_live(&transaction, 10_999).is_ok());
        assert!(require_live(&transaction, 11_000).is_err());

        let wait = Wait {
            timeout: std::time::Duration::from_millis(5),
            interval: std::time::Duration::from_millis(1),
        };
        let refused = wait
            .drive(
                &step,
                false,
                || require_live(&transaction, 11_000),
                |_| Ok(None),
                |_| panic!("an expired transfer was sent"),
                || false,
            )
            .unwrap_err();
        assert!(refused.to_string().contains("--retry"), "{refused}");
        // Nothing was marked as sent, so the lapse may close even this transfer.
        assert!(!step.submission_recorded().unwrap());
        assert!(closes_when_lapsed(&step).unwrap());
    }

    #[test]
    fn an_interrupted_final_observation_completes_from_its_retained_evidence() {
        use iroha_sccp_wallet::flow::SccpFlowPhaseV1;
        let (_dir, flow) = test_flow("observe-complete-");
        let mut items =
            vec![evidence("taira.final_message_status", &norito::json!({"n": 1})).unwrap()];
        bind_flow(&flow, &mut items);
        // The run ended between retaining the status and recording it as the outcome.
        drop(
            flow.prepare(
                SccpFlowActionV1::ObserveComplete,
                SccpNetworkV1::SoraTaira,
                Vec::new(),
                items.clone(),
            )
            .unwrap(),
        );
        assert_ne!(flow.phase().unwrap(), SccpFlowPhaseV1::Complete);
        let step = flow.pending().unwrap().unwrap();
        complete_observation(&step, &[4; 32]).unwrap();
        let outcome = step.outcome().unwrap().unwrap();
        assert_eq!(outcome.outcome, SccpStepOutcomeKindV1::Confirmed);
        assert_eq!(outcome.transaction, vec![4; 32]);
        assert_eq!(outcome.evidence, items);
        drop(step);
        assert_eq!(flow.phase().unwrap(), SccpFlowPhaseV1::Complete);
    }

    fn ended(outcome: SccpStepOutcomeKindV1) -> SccpJournalOutcomeV1 {
        SccpJournalOutcomeV1 {
            outcome,
            transaction: vec![1; 32],
            evidence: vec![evidence("seen", &norito::json!({"block": 7})).unwrap()],
        }
    }

    #[test]
    fn a_step_is_superseded_unless_its_own_receipt_confirms_it_or_waits_above_the_cut() {
        use SccpStepOutcomeKindV1::{Confirmed, Failed, Superseded};
        use native_receipt::Observation;
        let above = || Observation::AboveCut(std::num::NonZeroU64::new(9).unwrap());
        for (observation, asked, with, without) in [
            (
                Observation::Proven(ended(Confirmed)),
                false,
                Some(Confirmed),
                Some(Confirmed),
            ),
            (
                Observation::Proven(ended(Failed)),
                true,
                Some(Superseded),
                Some(Failed),
            ),
            (Observation::Unknown, true, Some(Superseded), None),
            (above(), false, None, None),
        ] {
            let again = match &observation {
                Observation::Proven(outcome) => Observation::Proven(outcome.clone()),
                Observation::AboveCut(_) => above(),
                Observation::Unknown => Observation::Unknown,
            };
            let mut question = false;
            let outcome = concluded(observation, || {
                question = true;
                Ok(Some(ended(Superseded)))
            })
            .unwrap();
            assert_eq!(
                (question, outcome.map(|outcome| outcome.outcome)),
                (asked, with)
            );
            let outcome = concluded(again, || Ok(None)).unwrap();
            assert_eq!(outcome.map(|outcome| outcome.outcome), without);
        }
    }

    /// A run that breaks off leaves its advance in the journal, and Taira may have refused it
    /// because somebody else was faster. The next run finds it, sends no other one and goes on.
    #[test]
    fn a_refused_advance_is_found_again_and_stops_neither_claim_nor_refund() {
        for (kind, proof) in [
            (SccpFlowKindV1::Inbound, SccpFlowActionV1::ProveInbound),
            (SccpFlowKindV1::Refund, SccpFlowActionV1::ProveVoid),
        ] {
            goes_on_after_a_refused_advance(kind, proof);
        }
    }

    fn goes_on_after_a_refused_advance(kind: SccpFlowKindV1, proof: SccpFlowActionV1) {
        let (_dir, flow) = test_flow_of(kind, "advance-");
        let prepare = |action, submission: &[u8]| {
            let mut items = vec![evidence("source", &norito::json!({"nonce": 3})).unwrap()];
            bind_intent(&mut items, intent(submission));
            bind_flow(&flow, &mut items);
            flow.prepare(action, SccpNetworkV1::SoraTaira, submission.to_vec(), items)
        };
        let wait = Wait {
            timeout: std::time::Duration::from_secs(5),
            interval: std::time::Duration::from_millis(1),
        };
        let step = prepare(SccpFlowActionV1::Advance, &[1, 2, 3]).unwrap();
        let refused = wait
            .drive(
                &step,
                false,
                || Ok(()),
                |_| concluded(native_receipt::Observation::Unknown, || Ok(None)),
                |_| Err(eyre!("the advance does not move the head").wrap_err(catch_up::NOT_TAKEN)),
                || false,
            )
            .unwrap_err();
        let text = format!("{refused:#}");
        assert!(text.contains("export a newer cut"), "{text}");
        assert!(text.contains("does not move the head"), "{text}");
        // The relayers start again at once only if nothing is known to be on its way.
        assert!(!text.contains("the transaction was sent"), "{text}");
        drop(step);
        assert!(prepare(proof, &[4, 5, 6]).is_err());

        let step = flow.pending().unwrap().expect("the same advance");
        assert_eq!(step.record().action, SccpFlowActionV1::Advance);
        assert_eq!(step.record().submission, [1, 2, 3]);
        let outcome = wait
            .drive(
                &step,
                false,
                || panic!("nothing is sent"),
                |_| {
                    concluded(native_receipt::Observation::Unknown, || {
                        Ok(Some(ended(SccpStepOutcomeKindV1::Superseded)))
                    })
                },
                |_| panic!("the advance is sent twice"),
                || false,
            )
            .unwrap();
        assert!(confirmed(outcome.as_ref()));
        drop(step);
        assert!(flow.pending().unwrap().is_none());
        let next = prepare(proof, &[4, 5, 6]).unwrap();
        assert_eq!(next.record().action, proof);
    }

    #[test]
    fn a_wait_outlives_failed_observations_only_after_the_dispatch() {
        let (_dir, flow) = test_flow("wait-");
        let prepare = |bytes: Vec<u8>| {
            prepare_ton_original(
                &flow,
                SccpNetworkV1::TonMainnet,
                SccpFlowActionV1::Burn,
                vec![evidence("verified.burn_intent", &norito::json!({"amount": "15"})).unwrap()],
                |_| Ok(bytes),
            )
            .unwrap()
        };
        let wait = Wait {
            timeout: std::time::Duration::from_secs(60),
            interval: std::time::Duration::from_millis(1),
        };
        let confirmed = || SccpJournalOutcomeV1 {
            outcome: SccpStepOutcomeKindV1::Confirmed,
            transaction: vec![1; 32],
            evidence: vec![evidence("receipt", &norito::json!({"status": 1})).unwrap()],
        };
        let step = prepare(vec![1, 2, 3]);
        // An unreadable chain could hide an earlier outcome, so nothing is sent.
        let refused = wait.drive(
            &step,
            false,
            || panic!("the guard runs after reconciliation"),
            |_| Err(eyre!("endpoint unavailable")),
            |_| panic!("dispatched without reconciliation"),
            || false,
        );
        assert!(refused.is_err());
        assert!(!step.submission_recorded().unwrap());

        // The outcome stays unknown for the whole wait: the caller learns why.
        let mut reads = 0;
        let unknown = Wait {
            timeout: std::time::Duration::from_millis(5),
            ..wait
        }
        .drive(
            &step,
            false,
            || Ok(()),
            |_| {
                reads += 1;
                eyre::ensure!(reads == 1, "endpoint unavailable");
                Ok(None)
            },
            |_| Ok(()),
            || false,
        )
        .unwrap_err();
        assert!(reads >= 2, "{reads}");
        assert!(format!("{unknown:#}").contains("endpoint unavailable"));
        assert!(unknown.to_string().contains("run the same command again"));
        assert!(unknown.is::<Sent>());
        assert!(step.submission_recorded().unwrap());
        assert!(step.outcome().unwrap().is_none());

        // A resumed wait reconciles first, then rides out a failure in between.
        let mut answers = [
            Ok(None),
            Ok(None),
            Err(eyre!("endpoint unavailable")),
            Ok(Some(confirmed())),
        ]
        .into_iter();
        let outcome = wait
            .drive(
                &step,
                false,
                || panic!("a resumed wait does not ask the guard"),
                |_| answers.next().unwrap(),
                |_| panic!("a resumed wait does not rebroadcast"),
                || false,
            )
            .unwrap();
        assert_eq!(outcome, Some(confirmed()));
        assert_eq!(step.outcome().unwrap(), Some(confirmed()));
    }

    /// Somebody else's transfer changed what the cut holds. Waiting on could never end well.
    #[test]
    fn a_wait_ends_at_once_when_the_chain_has_passed_the_cut() {
        let (_dir, flow) = test_flow("passed-");
        let step = prepare_ton_original(
            &flow,
            SccpNetworkV1::TonMainnet,
            SccpFlowActionV1::Burn,
            vec![evidence("verified.burn_intent", &norito::json!({"amount": "15"})).unwrap()],
            |_| Ok(vec![1, 2, 3]),
        )
        .unwrap();
        let mut reads = 0;
        let error = Wait {
            timeout: std::time::Duration::from_secs(600),
            interval: std::time::Duration::from_millis(1),
        }
        .drive(
            &step,
            false,
            || Ok(()),
            |_| {
                reads += 1;
                if reads == 1 {
                    return Ok(None);
                }
                Err(eyre!("another value").wrap_err(origin::CutPassed))
            },
            |_| Ok(()),
            || false,
        )
        .unwrap_err();
        assert_eq!(reads, 2);
        assert!(
            format!("{error:#}").contains("export a newer cut"),
            "{error:#}"
        );
        assert!(step.submission_recorded().unwrap());
        assert!(step.outcome().unwrap().is_none());
    }

    /// A result above the selected cut can never be proven by the same call.
    #[test]
    fn a_hopeless_wait_ends_at_once_and_leaves_the_step_open() {
        let (_dir, flow) = test_flow("hopeless-");
        let step = prepare_ton_original(
            &flow,
            SccpNetworkV1::TonMainnet,
            SccpFlowActionV1::Burn,
            vec![evidence("verified.burn_intent", &norito::json!({"amount": "15"})).unwrap()],
            |_| Ok(vec![1, 2, 3]),
        )
        .unwrap();
        let reads = std::cell::Cell::new(0);
        let started = std::time::Instant::now();
        let outcome = Wait {
            timeout: std::time::Duration::from_secs(600),
            interval: std::time::Duration::from_millis(1),
        }
        .drive(
            &step,
            false,
            || Ok(()),
            |_| {
                reads.set(reads.get() + 1);
                Ok(None)
            },
            |_| Ok(()),
            || reads.get() >= 2,
        )
        .unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(60));
        // One look before the dispatch and one after it, then no further poll.
        assert_eq!((outcome, reads.get()), (None, 2));
        assert!(step.submission_recorded().unwrap());
        assert!(step.outcome().unwrap().is_none());
    }

    #[test]
    fn the_newer_cut_hint_names_both_blocks() {
        let hint = newer_cut_hint(17, 12);
        assert!(
            hint.contains("block 17, after the selected cut 12"),
            "{hint}"
        );
        assert!(hint.contains("cut at block 17 or later"), "{hint}");
    }

    #[test]
    fn flow_intent_is_domain_separated_and_exact() {
        use sha2::{Digest as _, Sha256};
        assert_ne!(intent(b"a"), Sha256::digest(b"a").as_slice());
        assert_ne!(intent(b"a"), intent(b"a\0"));
        assert_eq!(intent(b"a"), intent(b"a"));
        let item = evidence("source", &norito::json!({"nonce": 3})).unwrap();
        assert_eq!(item.label, "source");
        assert_eq!(
            norito::json::from_slice::<norito::json::Value>(&item.bytes).unwrap()["nonce"].as_u64(),
            Some(3)
        );
        assert!(!confirmed(None));
    }

    #[test]
    fn original_action_intent_remains_exact_after_terminal_retry() {
        let original = intent(b"original recipient and amount");
        let item = SccpEvidenceItemV1 {
            label: "sccp.flow.intent".to_owned(),
            bytes: original.to_vec(),
        };
        assert!(check_intent(std::slice::from_ref(&item), &original).is_ok());
        assert!(
            check_intent(
                std::slice::from_ref(&item),
                &intent(b"replacement recipient")
            )
            .is_err()
        );
        assert!(check_intent(&[], &original).is_err());
        assert!(check_intent(&[item.clone(), item], &original).is_err());
        let target = |n: u64| SccpEvidenceItemV1 {
            label: "sccp.prerequisite.target".to_owned(),
            bytes: n.to_be_bytes().to_vec(),
        };
        assert!(newer_prerequisite(&[target(1)], &[target(2)]));
        assert!(!newer_prerequisite(&[target(2)], &[target(2)]));
        assert!(!newer_prerequisite(&[target(2)], &[target(1)]));
        assert!(!newer_prerequisite(&[target(0)], &[target(1)]));
        assert!(!newer_prerequisite(&[], &[target(1)]));
    }
}
