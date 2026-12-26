//! Hold the deciding bank vote through real Global admission refusal and quorum loss.

use super::*;
use iroha::workflow::{
    AttemptEvidenceKindV1, TransactionIdentityV1, TransactionOperationV1, WorkflowId,
    WorkflowKindV1, contract::MAX_DISPATCHES_PER_IDENTITY_V1,
};
use iroha_config::base::toml::WriteExt as _;
use iroha_data_model::{
    isi::SetParameter,
    parameter::{Parameter, system::SumeragiParameter},
    sumeragi_finality::authenticate_signed_genesis_v1,
};
use std::borrow::Cow;
use tokio::time::Instant;
use toml::Table;

#[test]
#[ignore = "12 validators across 3 roots; needs three isolated network permits and --test-threads=1"]
fn signed_vote_survives_queue_refusal_partition_and_first_prepare_lag() -> Result<()> {
    let exchange = Exchange::start(InitialRelays::Deferred)?;
    run_refusal(&exchange, true)
}

// No post-genesis parameter changes. Read CT5 from the signed instructions,
// since the reduced pacemaker parameter record does not carry this field.
fn freshness_limit(global: &Root) -> Result<u64> {
    let genesis = authenticate_signed_genesis_v1(&global.genesis_wire, &global.pins)?;
    let mut limit = None;
    for transaction in genesis.block().external_transactions() {
        let Executable::Instructions(instructions) = transaction.instructions() else {
            return Err(eyre!("expected native Global genesis"));
        };
        for instruction in instructions {
            if let Some(set) = instruction.as_any().downcast_ref::<SetParameter>()
                && let Parameter::Sumeragi(SumeragiParameter::DueWorkMaxLagMs(lag)) = set.inner()
            {
                ensure!(limit.replace(lag.get()).is_none(), "duplicate CT5 limit");
            }
        }
    }
    limit.ok_or_else(|| eyre!("signed Global genesis omitted CT5 limit"))
}

pub(super) struct Carrier {
    pub(super) bytes: Vec<u8>,
    workflow: WorkflowId,
    identity: TransactionIdentityV1,
    first_sequence: u64,
    stale_after_ms: u64,
    expires_ms: u64,
}

// Bank B produces exactly one proof. A different journal or replacement
// identity fails even if it carries an identical No.
fn vote_journal(exchange: &Exchange) -> Result<Option<(WorkflowId, u64, TransactionOperationV1)>> {
    let mut found = None;
    visit_journals(exchange, 2, |journal| {
        ensure!(found.is_none(), "second Bank B workflow");
        ensure!(
            journal.identity.kind == WorkflowKindV1::AmxRelay
                && journal.identity.network == exchange.roots[0].network.network_id().to_string()
        );
        let id = journal.id();
        ensure!(journal.steps.len() == 1, "expected one Global vote");
        let op = journal
            .steps
            .into_iter()
            .next()
            .and_then(|step| step.transaction)
            .ok_or_else(|| eyre!("missing vote operation"))?;
        ensure!(op.attempts.len() <= 1, "replacement Bank B vote");
        found = Some((id, journal.sequence, op));
        Ok(())
    })?;
    Ok(found)
}

// In this single transaction step, Signed can return to Signed only via
// DispatchIntent and DispatchNotAdmitted. Each persists one sequence number.
// Preflight failures do not write either transition.
fn refused_rounds(first: u64, current: u64, op: &TransactionOperationV1) -> Result<u64> {
    let [attempt] = op.attempts.as_slice() else {
        return Err(eyre!("expected one signed attempt"));
    };
    ensure!(
        op.state == TransactionStateV1::Signed
            && attempt.identity.is_some()
            && attempt.dispatch_ordinal == 0
            && attempt.possible_admissions == 0
            && attempt.evidence.is_none(),
        "queue refusal consumed the original attempt"
    );
    let delta = current
        .checked_sub(first)
        .ok_or_else(|| eyre!("journal regressed"))?;
    ensure!(delta % 2 == 0, "incomplete queue refusal");
    Ok(delta / 2)
}

#[test]
fn a_signed_snapshot_alone_or_a_possible_admission_cannot_prove_backpressure() -> Result<()> {
    let mut op = TransactionOperationV1 {
        state: TransactionStateV1::Signed,
        attempts: vec![iroha::workflow::TransactionAttemptV1 {
            ordinal: 1,
            identity: Some(TransactionIdentityV1 {
                signed_transaction_hash: [3; 32],
                entrypoint_hash: [5; 32],
            }),
            dispatch_ordinal: 0,
            possible_admissions: 0,
            evidence: None,
        }],
        unsigned_payload: None,
        signed_transaction: Some(vec![1]),
    };
    assert_eq!(refused_rounds(7, 7, &op)?, 0);
    assert!(refused_rounds(7, 6, &op).is_err());
    assert!(refused_rounds(7, 8, &op).is_err());
    assert_eq!(refused_rounds(7, 25, &op)?, 9);
    op.attempts[0].possible_admissions = 1;
    assert!(refused_rounds(7, 25, &op).is_err());
    op.attempts[0].possible_admissions = 0;
    op.state = TransactionStateV1::Submitting;
    assert!(refused_rounds(7, 25, &op).is_err());
    Ok(())
}

async fn wait_for_refusals(exchange: &Exchange, tx: [u8; 32], lag: u64) -> Result<Carrier> {
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut original: Option<Carrier> = None;
    while Instant::now() < deadline {
        if let Some((workflow, sequence, op)) = vote_journal(exchange)? {
            if let Some(saved) = &original {
                ensure!(
                    workflow == saved.workflow
                        && op.current_identity() == Some(saved.identity)
                        && op.signed_transaction.as_ref() == Some(&saved.bytes),
                    "queue pressure changed the original vote"
                );
                if op.state != TransactionStateV1::Submitting {
                    let rounds = refused_rounds(saved.first_sequence, sequence, &op)?;
                    if rounds > u64::from(MAX_DISPATCHES_PER_IDENTITY_V1) {
                        ensure!(Instant::now() < deadline, "late refusal evidence");
                        eprintln!(
                            "Global refused {rounds} dispatches of Bank B vote {} at journal sequences {}..={sequence}, zero possible admissions",
                            hex::encode(saved.identity.signed_transaction_hash),
                            saved.first_sequence,
                        );
                        return original.ok_or_else(|| eyre!("lost original vote"));
                    }
                }
            } else if op.state == TransactionStateV1::Signed {
                refused_rounds(sequence, sequence, &op)?;
                let bytes = op
                    .signed_transaction
                    .ok_or_else(|| eyre!("missing signed vote"))?;
                let signed = verify_refusal(exchange, tx, &bytes, &op.attempts[0])?;
                let created = u64::try_from(signed.creation_time().as_millis())?;
                let ttl = signed
                    .time_to_live()
                    .ok_or_else(|| eyre!("missing vote lifetime"))?;
                original = Some(Carrier {
                    bytes,
                    workflow,
                    identity: op.attempts[0]
                        .identity
                        .ok_or_else(|| eyre!("missing identity"))?,
                    first_sequence: sequence,
                    stale_after_ms: created
                        .checked_add(lag)
                        .ok_or_else(|| eyre!("CT5 overflow"))?,
                    expires_ms: created
                        .checked_add(u64::try_from(ttl.as_millis())?)
                        .ok_or_else(|| eyre!("vote expiry overflow"))?,
                });
            } else {
                ensure!(
                    op.attempts.iter().all(|a| a.possible_admissions == 0),
                    "the byte-limited endpoint must refuse the first vote"
                );
            }
        }
        tokio::time::sleep_until((Instant::now() + Duration::from_millis(200)).min(deadline)).await;
    }
    Err(eyre!(
        "no sustained Global queue refusal for the original Bank B vote"
    ))
}

pub(super) fn interrupt(exchange: &Exchange, tx: [u8; 32], yes_height: u64) -> Result<Carrier> {
    let global = &exchange.roots[0];
    let bank = &exchange.roots[2];
    let lag = freshness_limit(global)?;
    let voters = global.network.validators();
    let ingress = &voters[0];
    // Restrict only the actual Torii ingress queue. No dummy transactions,
    // peer fault hooks, modified chain policy or test-side vote submissions.
    let limited = Table::new().write(["queue", "max_retained_bytes"], 1_i64);
    exchange.runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(120), async {
            global.network.ensure_blocks(yes_height).await?;
            ingress.shutdown().await;
            ingress
                .start_checked(
                    global
                        .network
                        .config_layers_for_peer(ingress)
                        .chain([Cow::Borrowed(&limited)]),
                    None,
                )
                .await
        })
        .await?
    })?;
    let client = ingress
        .client()
        .with_request_deadline(std::time::Instant::now() + Duration::from_secs(10))?;
    let key = client
        .client()
        .operator_key_pair()
        .cloned()
        .ok_or_else(|| eyre!("missing Global queue diagnostics operator"))?;
    let status = client.operator_client(key)?.consensus().diagnostics()?;
    ensure!(
        status.tx_queue_max_retained_bytes == 1
            && status.tx_queue_depth == 0
            && status.tx_queue_retained_bytes == 0
            && status.tx_queue_saturated_by_bytes,
        "expected an empty one-byte Global queue, got depth={} limit={}",
        status.tx_queue_depth,
        status.tx_queue_max_retained_bytes
    );
    exchange.runtime.block_on(bank.restart_service())?;
    let original = exchange
        .runtime
        .block_on(wait_for_refusals(exchange, tx, lag))?;
    // Remove the actual route and quorum. The two live Global validators
    // cannot decide. Reopen B's original journal while still disconnected.
    exchange.runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(120), async {
            ingress.shutdown().await;
            voters[1].shutdown().await;
        })
        .await?;
        bank.restart_all().await?;
        let deadline = Instant::now() + Duration::from_secs(120);
        let remaining = original.stale_after_ms.saturating_sub(now_ms()?);
        let survivors = &voters[2..];
        crate::status_poll::observe_idle_until(
            deadline,
            Duration::from_millis(remaining.saturating_add(1)).max(Duration::from_secs(3)),
            |until| async move {
                for peer in survivors {
                    let status = crate::status_poll::read_until(until, || peer.status()).await?;
                    ensure!(
                        status.blocks == yes_height,
                        "Global advanced without a quorum"
                    );
                }
                Ok(())
            },
        )
        .await?;
        bank.pause_service().await
    })?;
    let observed = now_ms()?;
    ensure!(observed > original.stale_after_ms && observed < original.expires_ms);
    eprintln!(
        "Global quorum unavailable at height={yes_height}, signed CT5 lag_ms={lag}, vote_limit_ms={} observed_ms={observed}",
        original.stale_after_ms
    );
    let (workflow, _, op) = vote_journal(exchange)?.ok_or_else(|| eyre!("lost Bank B vote"))?;
    ensure!(
        workflow == original.workflow
            && op.current_identity() == Some(original.identity)
            && op.signed_transaction.as_ref() == Some(&original.bytes)
            && op.attempts[0].evidence.is_none(),
        "partition replaced or closed the original vote"
    );
    Ok(original)
}

impl Carrier {
    // The caller authenticated the sole successful input of this Global
    // Decision block. CT5 constrains the proposal, not transaction age.
    pub(super) fn verify_closure(&self, exchange: &Exchange, height: u64, time: u64) -> Result<()> {
        ensure!(
            time > self.stale_after_ms && time < self.expires_ms,
            "expected a Decision after the CT5 lag but inside the original signed vote lifetime"
        );
        exchange.runtime.block_on(async {
            let deadline = Instant::now() + Duration::from_secs(120);
            while Instant::now() < deadline {
                let (workflow, _, op) = vote_journal(exchange)?.ok_or_else(|| eyre!("missing recovered journal"))?;
                ensure!(workflow == self.workflow && op.current_identity() == Some(self.identity));
                if op.state == TransactionStateV1::Finalized {
                    ensure!(op.attempts[0].evidence.as_ref().is_some_and(|ev|
                        ev.kind == AttemptEvidenceKindV1::Applied && ev.block_height == Some(height)));
                    ensure!(Instant::now() < deadline, "late journal closure evidence");
                    eprintln!("original Bank B vote certified at Global {height} time_ms={time} signed_at_plus_lag_ms={} expires_ms={}", self.stale_after_ms, self.expires_ms);
                    return Ok(());
                }
                tokio::time::sleep_until((Instant::now() + Duration::from_millis(200)).min(deadline)).await;
            }
            Err(eyre!("Bank B did not close the original vote at Global height {height}"))
        })
    }
}
