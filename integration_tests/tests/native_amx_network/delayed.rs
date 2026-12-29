//! Hold an original Prepare or deciding vote through real queue refusal and quorum loss.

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
    run_refusal(&exchange, Some(Restricted::Vote))
}

#[test]
#[ignore = "12 validators across 3 roots; needs three isolated network permits and --test-threads=1"]
fn signed_prepare_survives_bank_queue_refusal_partition_and_certified_abort() -> Result<()> {
    let exchange = Exchange::start(InitialRelays::Deferred)?;
    run_refusal(&exchange, Some(Restricted::Prepare))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Restricted {
    Prepare,
    Vote,
}

impl Restricted {
    fn route(self) -> (usize, usize) {
        match self {
            Self::Prepare => (0, 1), // Global sends the funded leg to bank A.
            Self::Vote => (2, 0),    // Bank B sends the deciding No to Global.
        }
    }

    fn verify(
        self,
        exchange: &Exchange,
        tx: [u8; 32],
        bytes: &[u8],
        attempt: &iroha::workflow::TransactionAttemptV1,
    ) -> Result<SignedTransaction> {
        if self == Self::Vote {
            return verify_refusal(exchange, tx, bytes, attempt);
        }
        let signed = verify_signed_carrier(&exchange.roots[1], bytes, attempt)?;
        let Executable::Instructions(instructions) = signed.instructions() else {
            return Err(eyre!("expected a native Prepare"));
        };
        ensure!(instructions.len() == 1);
        let prepare = instructions[0]
            .as_any()
            .downcast_ref::<PrepareAmxV1>()
            .ok_or_else(|| eyre!("missing bank A Prepare"))?;
        ensure!(prepare.transaction.id()? == tx && prepare.dataspace == DATASPACES[0]);
        ensure!(matches!(&prepare.begin.record,
            AmxRecordV1::Begin(begin) if begin.matches(&prepare.transaction)));
        Ok(signed)
    }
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
    restricted: Restricted,
    workflow: WorkflowId,
    identity: TransactionIdentityV1,
    first_sequence: u64,
    stale_after_ms: u64,
    expires_ms: u64,
}

// A source can have other destinations. Before the Decision, Global has
// exactly one carrier for A, and B has exactly one carrier for Global.
fn carrier_journal(
    exchange: &Exchange,
    restricted: Restricted,
) -> Result<Option<(WorkflowId, u64, TransactionOperationV1)>> {
    let (source, destination) = restricted.route();
    let network = exchange.roots[destination].network.network_id().to_string();
    let mut found = None;
    visit_journals(exchange, source, |journal| {
        ensure!(journal.identity.kind == WorkflowKindV1::AmxRelay);
        if restricted == Restricted::Prepare && journal.identity.network != network {
            return Ok(());
        }
        ensure!(journal.identity.network == network);
        ensure!(found.is_none(), "second {restricted:?} workflow");
        let id = journal.id();
        ensure!(journal.steps.len() == 1, "expected one {restricted:?} step");
        let op = journal
            .steps
            .into_iter()
            .next()
            .and_then(|step| step.transaction)
            .ok_or_else(|| eyre!("missing {restricted:?} operation"))?;
        ensure!(op.attempts.len() <= 1, "replacement {restricted:?} carrier");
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

async fn wait_for_refusals(
    exchange: &Exchange,
    tx: [u8; 32],
    lag: u64,
    restricted: Restricted,
) -> Result<Carrier> {
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut original: Option<Carrier> = None;
    while Instant::now() < deadline {
        if let Some((workflow, sequence, op)) = carrier_journal(exchange, restricted)? {
            if let Some(saved) = &original {
                ensure!(
                    workflow == saved.workflow
                        && op.current_identity() == Some(saved.identity)
                        && op.signed_transaction.as_ref() == Some(&saved.bytes),
                    "queue pressure changed the original {restricted:?}"
                );
                if op.state != TransactionStateV1::Submitting {
                    let rounds = refused_rounds(saved.first_sequence, sequence, &op)?;
                    if rounds > u64::from(MAX_DISPATCHES_PER_IDENTITY_V1) {
                        ensure!(Instant::now() < deadline, "late refusal evidence");
                        eprintln!(
                            "destination refused {rounds} dispatches of {restricted:?} {} at journal sequences {}..={sequence}, zero possible admissions",
                            hex::encode(saved.identity.signed_transaction_hash),
                            saved.first_sequence,
                        );
                        return original.ok_or_else(|| eyre!("lost original {restricted:?}"));
                    }
                }
            } else if op.state == TransactionStateV1::Signed {
                refused_rounds(sequence, sequence, &op)?;
                let bytes = op
                    .signed_transaction
                    .ok_or_else(|| eyre!("missing signed {restricted:?}"))?;
                let signed = restricted.verify(exchange, tx, &bytes, &op.attempts[0])?;
                let created = u64::try_from(signed.creation_time().as_millis())?;
                let ttl = signed
                    .time_to_live()
                    .ok_or_else(|| eyre!("missing {restricted:?} lifetime"))?;
                original = Some(Carrier {
                    bytes,
                    restricted,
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
                        .ok_or_else(|| eyre!("{restricted:?} expiry overflow"))?,
                });
            } else {
                ensure!(
                    op.attempts.iter().all(|a| a.possible_admissions == 0),
                    "the byte-limited endpoint must refuse the first {restricted:?}"
                );
            }
        }
        tokio::time::sleep_until((Instant::now() + Duration::from_millis(200)).min(deadline)).await;
    }
    Err(eyre!(
        "no sustained queue refusal for the original {restricted:?}"
    ))
}

pub(super) fn interrupt(
    exchange: &Exchange,
    tx: [u8; 32],
    height: u64,
    restricted: Restricted,
) -> Result<Carrier> {
    let (source, destination) = restricted.route();
    let source = &exchange.roots[source];
    let destination = &exchange.roots[destination];
    // CT5 governs Global candidates. Use its signed interval as a duration
    // for the independent bank carrier, without imposing CT5 on that bank.
    let lag = freshness_limit(&exchange.roots[0])?;
    let voters = destination.network.validators();
    let ingress = &voters[0];
    // Restrict only the actual Torii ingress queue. No dummy transactions,
    // peer fault hooks, modified chain policy or test-side carrier submissions.
    let limited = Table::new().write(["queue", "max_retained_bytes"], 1_i64);
    exchange.runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(120), async {
            destination.network.ensure_blocks(height).await?;
            ingress.shutdown().await;
            ingress
                .start_checked(
                    destination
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
        .ok_or_else(|| eyre!("missing ingress queue diagnostics operator"))?;
    let status = client.operator_client(key)?.consensus().diagnostics()?;
    ensure!(
        status.tx_queue_max_retained_bytes == 1
            && status.tx_queue_depth == 0
            && status.tx_queue_retained_bytes == 0
            && status.tx_queue_saturated_by_bytes,
        "expected an empty one-byte destination queue, got depth={} limit={}",
        status.tx_queue_depth,
        status.tx_queue_max_retained_bytes
    );
    exchange.runtime.block_on(source.restart_service())?;
    let original = exchange
        .runtime
        .block_on(wait_for_refusals(exchange, tx, lag, restricted))?;
    // Remove the actual route and quorum. The two live destination voters
    // cannot decide. Reopen the source journal while still disconnected.
    exchange.runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(120), async {
            ingress.shutdown().await;
            voters[1].shutdown().await;
        })
        .await?;
        source.restart_all().await?;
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
                        status.blocks == height,
                        "destination advanced without a quorum"
                    );
                }
                Ok(())
            },
        )
        .await?;
        source.pause_service().await
    })?;
    let observed = now_ms()?;
    ensure!(observed > original.stale_after_ms && observed < original.expires_ms);
    eprintln!(
        "{restricted:?} destination quorum unavailable at height={height}, signed CT5 lag_ms={lag}, signed_at_plus_lag_ms={} observed_ms={observed}",
        original.stale_after_ms
    );
    let (workflow, _, op) = carrier_journal(exchange, restricted)?
        .ok_or_else(|| eyre!("lost original {restricted:?}"))?;
    ensure!(
        workflow == original.workflow
            && op.current_identity() == Some(original.identity)
            && op.signed_transaction.as_ref() == Some(&original.bytes)
            && op.attempts[0].evidence.is_none(),
        "partition replaced or closed the original {restricted:?}"
    );
    Ok(original)
}

impl Carrier {
    // Use the exact certified cut whose balance evidence proved the escrow.
    pub(super) fn verify_prepare(
        &self,
        exchange: &Exchange,
        observer: &Observer,
    ) -> Result<CarrierReceipt> {
        ensure!(self.restricted == Restricted::Prepare);
        let receipt = observer
            .preparation
            .ok_or_else(|| eyre!("missing certified bank A Prepare"))?;
        let block = observer
            .tip
            .as_ref()
            .ok_or_else(|| eyre!("missing bank A tip"))?;
        ensure!(receipt.height == 3 && block.height() == receipt.height);
        ensure!(block.block().network_entrypoints().count() == 1);
        let entry = proofs::evidence(block.block(), 0)?;
        let External(signed) = &entry.entrypoint else {
            return Err(eyre!("expected a signed bank A Prepare"));
        };
        ensure!(signed.encode_wire_v1()? == self.bytes && signed.hash() == receipt.hash);
        ensure!(Hash::new(&self.bytes) == receipt.wire);
        self.verify_closure(exchange, receipt.height, block.header().creation_time_ms)?;
        Ok(receipt)
    }

    // The caller authenticated the sole successful input of the destination block.
    pub(super) fn verify_closure(&self, exchange: &Exchange, height: u64, time: u64) -> Result<()> {
        ensure!(
            time > self.stale_after_ms && time < self.expires_ms,
            "expected destination execution after the signed lag and before the carrier deadline"
        );
        exchange.runtime.block_on(async {
            let deadline = Instant::now() + Duration::from_secs(120);
            while Instant::now() < deadline {
                let (workflow, _, op) = carrier_journal(exchange, self.restricted)?.ok_or_else(|| eyre!("missing recovered journal"))?;
                ensure!(workflow == self.workflow && op.current_identity() == Some(self.identity));
                if op.state == TransactionStateV1::Finalized {
                    ensure!(op.attempts[0].evidence.as_ref().is_some_and(|ev|
                        ev.kind == AttemptEvidenceKindV1::Applied && ev.block_height == Some(height)));
                    ensure!(Instant::now() < deadline, "late journal closure evidence");
                    eprintln!("original {:?} certified at destination height={height} time_ms={time} signed_at_plus_lag_ms={} expires_ms={}", self.restricted, self.stale_after_ms, self.expires_ms);
                    return Ok(());
                }
                tokio::time::sleep_until((Instant::now() + Duration::from_millis(200)).min(deadline)).await;
            }
            Err(eyre!("source did not close the original carrier at destination height {height}"))
        })
    }
}
