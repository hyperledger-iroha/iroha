//! Journaled Solana steps.
//!
//! The finalized account that a step changes decides its outcome, not the transaction: a relayer
//! can do the same thing first. A transaction expires within minutes. Once a finalized block is
//! higher than the last that could include it, it either has an outcome or never gets one, so the
//! step can be closed and repeated. A repeated mint, void or burn finds the account of the first
//! one, and the program refuses it.

use iroha_sccp::solana::address;
use iroha_sccp_wallet::pure::solana::transaction::SolanaKeyV1;

use super::*;
use crate::sccp::solana::{Call, Prepared, Seen, SolanaDestination, SolanaEffect};

/// Label of the retained [`SolanaEffect`].
const EFFECT: &str = "solana.effect";
/// Label of the last block height that can include the transaction.
const EXPIRY: &str = "solana.last_valid_height";
const CHAIN: SccpNetworkV1 = SccpNetworkV1::SolanaMainnet;

/// Do `call` once and wait for it; true when its effect is finalized. A retained attempt goes on
/// where it stopped, and an effect that is there already costs nothing.
pub(in crate::sccp) fn solana<C: RunContext>(
    context: &mut C,
    (flow, action): (&Flow, SccpFlowActionV1),
    destination: &SolanaDestination,
    key: &SolanaKeyV1,
    call: &Call,
    mut items: Vec<SccpEvidenceItemV1>,
) -> Result<bool> {
    check_action_intent(flow, action)?;
    let digest = intent(&norito::json::to_vec(&call.effect)?);
    let step = match flow.find_intent(action, &digest)? {
        Some(step) if !retry_allowed(flow, action, &step)? => step,
        _ => {
            ensure!(
                flow.pending()?.is_none(),
                "recover the original pending step before preparing another"
            );
            match destination.seen(&call.effect)? {
                Seen::Absent => {}
                Seen::Applied(_) => {
                    context.println(format!(
                        "Nothing to send, this is done already: {}",
                        norito::json::to_json(&call.effect)?
                    ))?;
                    return Ok(true);
                }
                Seen::Excluded(reason) => return Err(eyre!(reason)),
            }
            let Prepared {
                raw,
                last_valid_height,
            } = destination.prepare(key, &call.instruction, flow.id().id[0])?;
            items.push(evidence(EFFECT, &call.effect)?);
            items.push(SccpEvidenceItemV1 {
                label: EXPIRY.to_owned(),
                bytes: last_valid_height.to_be_bytes().to_vec(),
            });
            bind_intent(&mut items, digest);
            bind_flow(flow, &mut items);
            flow.prepare(action, CHAIN, raw, items)?
        }
    };
    Ok(confirmed(
        run_step(context, flow, &step, destination, || Ok(()))?.as_ref(),
    ))
}

/// Go on with the newest retained step of `action`; false when a new one must be prepared.
/// `guard` must accept the first dispatch or a rebroadcast.
pub(in crate::sccp) fn recover_solana(
    context: &mut impl RunContext,
    (flow, action): (&Flow, SccpFlowActionV1),
    destination: &SolanaDestination,
    guard: impl FnOnce() -> Result<()>,
) -> Result<bool> {
    let Some(step) = flow.latest(action)? else {
        return Ok(false);
    };
    let outcome = run_step(context, flow, &step, destination, guard)?;
    Ok(outcome.is_none()
        || (action != SccpFlowActionV1::Checkpoint && !retry_allowed(flow, action, &step)?))
}

fn item<'a>(step: &'a SccpJournalStep, label: &str) -> Result<&'a [u8]> {
    let mut found = step
        .record()
        .evidence
        .iter()
        .filter(|item| item.label == label);
    match (found.next(), found.next()) {
        (Some(item), None) => Ok(&item.bytes),
        _ => Err(eyre!(
            "the retained step does not hold exactly one `{label}`"
        )),
    }
}

/// The outcome of a step from what the chain shows: whether it can still be included, what became
/// of the transaction (`Some(succeeded)` once finalized), and its effect. `None` means to wait.
fn outcome_of(
    expired: bool,
    transaction: Option<bool>,
    seen: Seen,
) -> Option<(SccpStepOutcomeKindV1, SccpEvidenceItemV1)> {
    let failed = |reason: String| {
        let item = SccpEvidenceItemV1 {
            label: "solana.failure".to_owned(),
            bytes: reason.into_bytes(),
        };
        Some((SccpStepOutcomeKindV1::Failed, item))
    };
    match (seen, transaction) {
        (Seen::Applied(data), _) => {
            let item = SccpEvidenceItemV1 {
                label: "solana.account".to_owned(),
                bytes: data,
            };
            Some((SccpStepOutcomeKindV1::Confirmed, item))
        }
        (Seen::Excluded(reason), _) => failed(reason),
        (Seen::Absent, Some(false)) => failed("Solana refused the transaction".to_owned()),
        (Seen::Absent, None) if expired => {
            failed("the transaction expired before a block included it".to_owned())
        }
        // Finalized and successful, but the endpoint that served the account lags behind.
        (Seen::Absent, _) => None,
    }
}

fn run_step(
    context: &mut impl RunContext,
    flow: &Flow,
    step: &SccpJournalStep,
    destination: &SolanaDestination,
    guard: impl FnOnce() -> Result<()>,
) -> Result<Option<SccpJournalOutcomeV1>> {
    check_flow(flow, step)?;
    ensure!(
        step.record().chain == CHAIN,
        "the retained step belongs to another network"
    );
    let effect: SolanaEffect = norito::json::from_slice(item(step, EFFECT)?)?;
    let last_valid_height = u64::from_be_bytes(item(step, EXPIRY)?.try_into()?);
    let raw = &step.record().submission;
    let id = iroha_sccp_rpc::solana::transaction_id(raw)
        .ok_or_else(|| eyre!("the retained Solana transaction is not signed"))?;
    let client = destination.client();
    let outcome = drive_and_wait(
        context,
        step,
        flow.rebroadcast,
        guard,
        |_| {
            // The height comes first, the account last. So a transaction that is still missing
            // cannot have been included in between.
            let expired = client.finalized_height()? > last_valid_height;
            let transaction = client.transaction_outcome(&id)?;
            let seen = destination.seen(&effect)?;
            let known = transaction.is_some();
            let finalized = transaction
                .filter(|outcome| outcome.finalized)
                .map(|outcome| outcome.succeeded);
            Ok(
                outcome_of(expired && !known, finalized, seen).map(|(outcome, item)| {
                    SccpJournalOutcomeV1 {
                        outcome,
                        transaction: raw[1..65].to_vec(),
                        evidence: vec![item],
                    }
                }),
            )
        },
        |raw| {
            client.send_transaction(raw)?;
            Ok(())
        },
    )?;
    let kind = outcome.as_ref().map(|outcome| outcome.outcome);
    let reason = outcome
        .iter()
        .filter(|outcome| outcome.outcome == SccpStepOutcomeKindV1::Failed)
        .flat_map(|outcome| &outcome.evidence)
        .map(|item| String::from_utf8_lossy(&item.bytes).into_owned())
        .next();
    let record = destination
        .record_address(&effect)?
        .map(|record| address::encode(&record));
    context.print_data(&norito::json!({
        "transaction": id,
        "record": record,
        "state": (match kind {
            Some(SccpStepOutcomeKindV1::Confirmed) => "confirmed",
            Some(SccpStepOutcomeKindV1::Failed) => "failed",
            Some(SccpStepOutcomeKindV1::Superseded) => "superseded",
            None => "awaiting_reconciliation",
        }),
        "reason": reason,
        "recovery": (recovery_hint(step.record().action, kind)),
    }))?;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_account_decides_and_only_expiry_closes_a_missing_transaction() {
        use SccpStepOutcomeKindV1::{Confirmed, Failed};
        let kind = |expired, transaction, seen| {
            outcome_of(expired, transaction, seen).map(|(outcome, _)| outcome)
        };
        for expired in [false, true] {
            for transaction in [None, Some(false), Some(true)] {
                let applied = Seen::Applied(vec![1]);
                assert_eq!(kind(expired, transaction, applied), Some(Confirmed));
                let excluded = Seen::Excluded("voided".to_owned());
                assert_eq!(kind(expired, transaction, excluded), Some(Failed));
            }
            // An endpoint that lags behind must not turn a success into a failure.
            assert_eq!(kind(expired, Some(true), Seen::Absent), None);
            assert_eq!(kind(expired, Some(false), Seen::Absent), Some(Failed));
        }
        assert_eq!(kind(false, None, Seen::Absent), None);
        assert_eq!(kind(true, None, Seen::Absent), Some(Failed));
    }

    #[test]
    fn a_step_retains_its_effect_and_expiry() {
        let (_root, step) = test_step("solana-step");
        assert!(
            item(&step, EFFECT).is_err(),
            "another chain's step has none"
        );
        let effect = SolanaEffect::Burned {
            owner: [1; 32],
            nonce: u64::MAX,
            amount: u64::MAX,
            recipient: vec![7; 40],
        };
        let kept = evidence(EFFECT, &effect).expect("evidence");
        assert_eq!(
            norito::json::from_slice::<SolanaEffect>(&kept.bytes).expect("the effect"),
            effect
        );
    }
}
