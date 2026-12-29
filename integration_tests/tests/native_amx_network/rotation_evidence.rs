//! Delayed source evidence and exact unknown carrier identity for the real rotation test.

use super::*;
use crate::amx_harness::{self as amx, proofs::Observer};
use iroha::workflow::{
    TransactionAttemptV1, TransactionIdentityV1, TransactionOperationV1, WorkflowJournalV1,
    contract::MAX_WORKFLOW_JOURNAL_BYTES_V1,
};
use iroha_data_model::sumeragi_finality::{VerifiedSumeragiBlock, authenticate_signed_genesis_v1};
use iroha_data_model::{
    isi::sumeragi_amx::{PrepareAmxV1, RelayGlobalAmxHandoffV1, SettleAmxV1},
    sumeragi_amx::{
        AmxBeginV1, AmxCertifiedBlockV1, AmxDebitApprovalV1, AmxRecordV1, AmxTransactionV1,
    },
    transaction::{Executable, SignedTransaction, TransactionEntrypoint},
};
use iroha_version::codec::DecodeVersioned as _;

use iroha_model_base::topology::DataSpaceId;

/// Compare the certified header and result independently of the valid quorum subset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BoundaryId {
    header: Hash,
    result: Hash,
}

impl BoundaryId {
    pub(super) fn new(header: &[u8], result: &[u8]) -> Self {
        Self {
            header: Hash::new(header),
            result: Hash::new(result),
        }
    }
}

pub(super) type BankHandoffs = [[amx::CarrierReceipt; 3]; 2];

// A stale previous-epoch proof can succeed as a no-op. It cannot stand in for an
// unobserved successor, even when its fee and execution evidence authenticate.
fn consume_boundary(
    expected: &mut &[BoundaryId],
    destination: DataSpaceId,
    handoff: &RelayGlobalAmxHandoffV1,
) -> Result<()> {
    let source = &handoff.proof.block;
    let actual = BoundaryId::new(&source.consensus_header, &source.result_preimage);
    ensure!(
        handoff.dataspace == destination && expected.first() == Some(&actual),
        "bank handoff must carry the next exact Global header and result to its own data space"
    );
    *expected = &expected[1..];
    Ok(())
}

#[test]
fn bank_handoffs_require_the_original_boundaries_in_order_once() {
    use iroha_data_model::sumeragi_amx::AmxHandoffProofV1;
    let [bank, other] = *amx::DATASPACES;
    let make = |dataspace, header, result| RelayGlobalAmxHandoffV1 {
        dataspace,
        proof: AmxHandoffProofV1 {
            block: AmxCertifiedBlockV1 {
                consensus_header: vec![header],
                result_preimage: vec![result],
                commit_qc: vec![],
            },
        },
    };
    let sources = [0_u8, 1, 2].map(|epoch| BoundaryId::new(&[epoch], &[epoch + 10]));
    let mut pending = sources.as_slice();
    consume_boundary(&mut pending, bank, &make(bank, 0, 10)).unwrap();
    for invalid in [
        make(bank, 0, 10),
        make(bank, 2, 12),
        make(other, 1, 11),
        make(bank, 1, 10),
        make(bank, 0, 11),
    ] {
        assert!(consume_boundary(&mut pending, bank, &invalid).is_err());
        assert_eq!(pending, &sources[1..]);
    }
    consume_boundary(&mut pending, bank, &make(bank, 1, 11)).unwrap();
    assert_eq!(pending, &sources[2..]);
    consume_boundary(&mut pending, bank, &make(bank, 2, 12)).unwrap();
    assert!(pending.is_empty());
    assert!(consume_boundary(&mut pending, bank, &make(bank, 2, 12)).is_err());
}

// Verification, execution evidence and canonical carrier encoding are synchronous.
// Even the last proof can finish that work after a timely HTTP response.
fn bank_scan_result<T>(deadline: tokio::time::Instant, bank: usize, result: T) -> Result<T> {
    ensure!(
        tokio::time::Instant::now() < deadline,
        "bank root {bank} exceeded the original proof observation deadline"
    );
    Ok(result)
}

#[test]
fn bank_handoff_scan_rejects_late_completion_even_with_no_boundaries_left() {
    let deadline = tokio::time::Instant::now() + WAIT;
    assert!(!bank_scan_result(deadline, 1, false).unwrap());
    assert!(bank_scan_result(deadline, 1, true).unwrap());
    let expired = tokio::time::Instant::now();
    assert!(bank_scan_result(expired, 2, false).is_err());
    assert!(bank_scan_result(expired, 2, true).is_err());
}

#[test]
fn bank_replay_scan_rejects_late_verified_rejection() {
    let deadline = tokio::time::Instant::now() + WAIT;
    bank_scan_result(deadline, 2, ()).unwrap();
    assert!(bank_scan_result(tokio::time::Instant::now(), 2, ()).is_err());
}

/// Wait until every bank root has applied one Global epoch handoff per boundary.
///
/// The Global relay delivers each boundary to every registered data space, including a
/// bank whose own obligation settled before the rotation. A restarted relay first rescans
/// its whole source history, so these deliveries can trail Global quiescence by minutes on
/// a loaded host; stable heights alone cannot show them. Each handoff is counted only from
/// an authenticated block whose execution output proves it succeeded. The bound covers one
/// complete relay rescan.
pub(super) fn wait_bank_handoffs(
    exchange: &amx::Exchange,
    boundaries: &[BoundaryId; 3],
) -> Result<BankHandoffs> {
    exchange.runtime.block_on(async {
        let deadline = tokio::time::Instant::now() + 2 * WAIT;
        let mut banks: Vec<[amx::CarrierReceipt; 3]> = Vec::with_capacity(2);
        for root in &exchange.roots[1..] {
            let client = root.client(&amx::genesis_key(root.index));
            let mut verifier = root.verifier()?;
            let mut expected = boundaries.as_slice();
            let mut applied = Vec::with_capacity(expected.len());
            let authority = if root.index == 2 {
                // Bank B's owner submits these boundaries while the relay is paused.
                amx::account(&amx::genesis_key(2))
            } else {
                amx::account(&amx::recovery(1))
            };
            loop {
                let tip = crate::status_poll::read_until(deadline, || async {
                    client.client().status().get().await.map_err(Into::into)
                })
                .await?
                .blocks;
                ensure!(tip <= fee_audit::MAX_BANK_HISTORY_HEIGHT, "bank handoff history exceeded workload bound");
                for at in verifier.authenticated_height().unwrap_or(0) + 1..=tip {
                    // Keep the shorter of the SDK's proof bound and the original
                    // deadline shared by both banks, including every rescan.
                    let proof = committee_observation_until(
                        deadline.into_std(),
                        amx::finality_proof(client.client(), at, root.scope),
                    )
                    .await??;
                    let block = verifier.verify(&proof)?;
                    for (index, entry) in block.block().network_entrypoints().enumerate() {
                        let TransactionEntrypoint::External(signed) = entry else {
                            continue;
                        };
                        let Executable::Instructions(instructions) = signed.instructions() else {
                            continue;
                        };
                        let Some(handoff) = instructions.iter().find_map(|instruction| {
                            instruction.as_any().downcast_ref::<RelayGlobalAmxHandoffV1>()
                        }) else {
                            continue;
                        };
                        let evidence = amx::proofs::evidence(block.block(), index.try_into()?)?;
                        block
                            .verify_transaction_execution(&root.network.network_id(), &evidence)?;
                        if evidence.output.result().is_ok() {
                            ensure!(instructions.len() == 1 && signed.authority() == &authority,
                                "bank handoff needs its original funded authority and one instruction");
                            consume_boundary(&mut expected, root.scope.dataspace_id(), handoff)?;
                            applied.push(amx::CarrierReceipt {
                                height: at,
                                hash: signed.hash(),
                                wire: Hash::new(signed.encode_wire_v1()?),
                            });
                        }
                    }
                }
                if bank_scan_result(deadline, root.index, expected.is_empty())? {
                    break;
                }
                tokio::time::sleep_until((tokio::time::Instant::now() + POLL).min(deadline)).await;
            }
            banks.push(applied.try_into().map_err(|_| eyre!("missing bank handoff"))?);
        }
        let handoffs = banks.try_into().map_err(|_| eyre!("missing bank history"))?;
        bank_scan_result(deadline, 2, handoffs)
    })
}

// The bank observer already authenticated the Commit for this exact transaction.
// Match its header and execution result in the independently verified Global
// prefix. Peers may have formed different exact quorums over those same bytes.
fn matches_original_commit(
    begin: &AmxBeginV1,
    decision: &AmxCertifiedBlockV1,
    header: &[u8],
    result: &[u8],
    height: u64,
    time_ms: u64,
) -> Result<bool> {
    if decision.consensus_header != header {
        return Ok(false);
    }
    ensure!(
        decision.result_preimage == result,
        "Global Commit result changed"
    );
    ensure!(
        height < EPOCH && !begin.is_due(height, time_ms),
        "Global Commit missed its original epoch-zero deadline"
    );
    Ok(true)
}

#[test]
fn rotation_commit_requires_the_original_result_and_signed_300_second_window() -> Result<()> {
    assert_eq!(ROTATION_DECISION_SECS, 300);
    let begin = AmxBeginV1 {
        tx: [1; 32],
        participants: amx::DATASPACES.to_vec(),
        deadline: 20,
        expires_at_ms: 10_000 + 1_000 * ROTATION_DECISION_SECS,
    };
    let decision = AmxCertifiedBlockV1 {
        consensus_header: vec![1],
        result_preimage: vec![2],
        commit_qc: vec![3],
    };
    let check = |header, result, height, time| {
        matches_original_commit(&begin, &decision, &[header], &[result], height, time)
    };
    assert!(!check(0, 2, 20, 309_999)?);
    assert!(check(1, 2, 20, 309_999)?);
    assert!(check(1, 0, 20, 309_999).is_err());
    assert!(check(1, 2, 20, 310_000).is_err());
    assert!(check(1, 2, 21, 309_999).is_err());
    let later = AmxBeginV1 {
        deadline: EPOCH + 1,
        ..begin
    };
    assert!(matches_original_commit(&later, &decision, &[1], &[2], EPOCH, 309_999).is_err());
    Ok(())
}

pub(super) async fn global_at(
    root: &amx::Root,
    height: u64,
    mut original: Option<(&AmxBeginV1, &AmxCertifiedBlockV1)>,
) -> Result<VerifiedSumeragiBlock> {
    ensure!((2..=ROTATION_HISTORY_BOUND).contains(&height));
    let mut verifier = root.verifier()?;
    let client = root.client(&amx::genesis_key(0));
    let mut last = None;
    for at in verifier.authenticated_height().unwrap_or(0) + 1..=height {
        let proof = amx::finality_proof(client.client(), at, root.scope).await?;
        let block = verifier.verify(&proof)?;
        if let Some((begin, decision)) = original
            && at > 1
        {
            let certificate = block
                .block()
                .commit_certificate()
                .ok_or_else(|| eyre!("missing Global commit certificate"))?;
            let time = block.certified_result().header().timestamp_ms();
            if matches_original_commit(
                begin,
                decision,
                certificate.consensus_header(),
                certificate.result_preimage(),
                block.height(),
                time,
            )? {
                eprintln!(
                    "verified Global Commit height={} time_ms={} deadline_height={} expires_at_ms={}",
                    block.height(),
                    time,
                    begin.deadline,
                    begin.expires_at_ms
                );
                original = None;
            }
        }
        last = Some(block);
    }
    ensure!(
        original.is_none(),
        "original Commit absent from Global history"
    );
    last.ok_or_else(|| eyre!("authenticated Global carrier absent"))
}

pub(super) fn assert_boundary(
    block: &VerifiedSumeragiBlock,
    epoch: u64,
    current: usize,
    successor: usize,
    generation: u64,
) -> Result<()> {
    let schedule = &block.commitment().schedule;
    let boundary = schedule
        .boundary
        .as_ref()
        .ok_or_else(|| eyre!("actual epoch boundary absent"))?;
    ensure!(
        schedule.current.authorization.epoch == epoch
            && schedule.current.committee.len() == current
            && boundary.next.authorization.epoch == epoch + 1
            && boundary.next.authorization.authority_generation == generation
            && boundary.next.committee.len() == successor,
        "original certified boundary must authorize the exact 4→7→4 history"
    );
    Ok(())
}

pub(super) fn wait_frozen_obligation(
    exchange: &amx::Exchange,
    transaction: &AmxTransactionV1,
    approval: &AmxDebitApprovalV1,
    original_prepare: &PendingCarrier,
    prepare_fee: &Quantity,
) -> Result<()> {
    let root = &exchange.roots[2];
    let tx = transaction.id()?;
    let mut observer = Observer::new(root, &exchange.roots[0])?;
    exchange.runtime.block_on(async {
        let deadline = tokio::time::Instant::now() + WAIT;
        let mut last_acquisition = None;
        let result = tokio::time::timeout_at(deadline, async {
        loop {
            let mut retry_delay = POLL;
            let attempt = async {
                observer.refresh(root, tx, deadline).await?;
                let proof = observer.world(root, approval, deadline).await?;
                if !observer.balance_observation(&proof, 1,
                    [amx::PRINCIPAL - 250, 0, 250], &[[amx::PRINCIPAL, 0, 0]],
                )? { return Ok(false); }
                let tip = observer
                    .tip
                    .as_ref()
                    .ok_or_else(|| eyre!("no original bank cut"))?;
                let world = proof.world.authenticate(tip)?;
                for signer in [amx::relay(2), amx::recovery(2)] {
                    world.verify_asset_absent(&AssetId::with_scope(
                        amx::fee_asset(),
                        amx::account(&signer),
                        AssetBalanceScope::Dataspace(amx::DATASPACES[1]),
                    ))?;
                }
                // Replay all original bank inputs: the exact previously signed
                // Prepare must consume its metered funding under the signed policy.
                let mut verifier = root.verifier()?;
                let mut prepared = false;
                for height in verifier.authenticated_height().unwrap_or(0) + 1..=tip.height() {
                    let proof =
                        amx::finality_proof(root.client(&amx::relay(2)).client(), height, root.scope)
                            .await?;
                    let block = verifier.verify(&proof)?;
                    for (index, input) in block.block().network_entrypoints().enumerate() {
                        let TransactionEntrypoint::External(signed) = input else {
                            continue;
                        };
                        let Executable::Instructions(instructions) = signed.instructions() else {
                            continue;
                        };
                        if !instructions.iter().any(|instruction| {
                            instruction
                                .as_any()
                                .downcast_ref::<PrepareAmxV1>()
                                .is_some_and(|prepare| {
                                    prepare.transaction.id().is_ok_and(|id| id == tx)
                                })
                        }) {
                            continue;
                        }
                        let evidence = amx::proofs::evidence(block.block(), index.try_into()?)?;
                        block
                            .verify_committed_transaction(&root.network.network_id(), &evidence)?;
                        let fee = evidence
                            .output
                            .result()
                            .nexus_fee_receipt()
                            .ok_or_else(|| eyre!("Prepare fee absent"))?;
                        fee.validate_for_network_input(&evidence.entrypoint, height)
                            .map_err(|error| eyre!(error))?;
                        ensure!(
                            signed.hash() == original_prepare.hash()
                                && &fee.fee_amount == prepare_fee
                                && fee.schedule.base_fee == Quantity::one()
                                && fee.schedule.per_byte_fee.is_zero()
                                && fee.schedule.per_instruction_fee == Quantity::one()
                                && fee.schedule.per_gas_unit_fee == Quantity::one(),
                            "the exact original Prepare consumes its independently computed metered funding"
                        );
                        prepared = true;
                    }
                }
                ensure!(
                    prepared,
                    "empty relay fee account must be explained by its successful original Prepare"
                );
                ensure!(
                    observer.delivery.is_none(),
                    "fee-blocked bank must retain its unresolved original escrow"
                );
                Ok::<_, eyre::Report>(true)
            }.await;
            match attempt {
                Ok(true) => return amx::require_timely_approval(
                    deadline,
                    last_acquisition.take(),
                    "original unresolved escrow proof deadline",
                ),
                Ok(false) => {},
                Err(error) => {
                    if !amx::proofs::retryable_approval_error(&error) {
                        if error.is::<tokio::time::error::Elapsed>() && tokio::time::Instant::now() >= deadline {
                            return Err(amx::proofs::approval_deadline_error(last_acquisition.take(), format!("original unresolved escrow HTTP deadline: {error}")));
                        }
                        return Err(error);
                    }
                    retry_delay = retry_delay.max(amx::proofs::approval_retry_delay(&error));
                    last_acquisition = Some(error);
                }
            }
            tokio::time::sleep_until(tokio::time::Instant::now().checked_add(retry_delay).unwrap_or(deadline).min(deadline)).await;
        }
        }).await;
        result.map_err(|error| amx::proofs::approval_deadline_error(last_acquisition,
            format!("original unresolved escrow proof deadline: {error}")))?
    })
}

#[tokio::test]
async fn frozen_escrow_rejects_a_ready_proof_after_the_original_deadline() -> Result<()> {
    let context = "original unresolved escrow proof deadline";
    let deadline = tokio::time::Instant::now();
    // Model the final ready poll after the synchronous Prepare verification.
    let verified = tokio::time::timeout_at(deadline, std::future::ready(true)).await?;
    assert!(verified);
    let late = amx::require_timely_approval(deadline, None, context).unwrap_err();
    assert_eq!(late.to_string(), context);
    amx::require_timely_approval(tokio::time::Instant::now() + WAIT, None, context)
}

pub(super) struct PendingCarrier {
    pub signed: SignedTransaction,
    pub bytes: Vec<u8>,
    pub dispatches: u8,
    pub possible_admissions: u8,
    pub sequence: u64,
    pub state: iroha::workflow::TransactionStateV1,
    pub expires_at_ms: u128,
}
impl std::ops::Deref for PendingCarrier {
    type Target = SignedTransaction;
    fn deref(&self) -> &Self::Target {
        &self.signed
    }
}
#[derive(Clone, Copy)]
pub(super) enum PendingKind {
    Prepare,
    Settle,
}

// External inputs have the same intent hash in both domains.
fn external_identity(hash: [u8; 32]) -> TransactionIdentityV1 {
    TransactionIdentityV1 {
        signed_transaction_hash: hash,
        entrypoint_hash: hash,
    }
}

fn pending_dispatch(attempts: &[TransactionAttemptV1], hash: [u8; 32]) -> Result<Option<(u8, u8)>> {
    let [attempt] = attempts else {
        return Err(eyre!("expected exactly one delayed carrier identity"));
    };
    ensure!(
        attempt.ordinal == 1
            && attempt.possible_admissions <= attempt.dispatch_ordinal
            && attempt.evidence.is_none()
            && attempt.identity == Some(external_identity(hash)),
        "delayed carrier differs from its original unresolved identity"
    );
    // DispatchIntent persists an ordinal before polling the transport. Only
    // a later journal entry establishes even a possible admission.
    Ok((attempt.possible_admissions > 0)
        .then_some((attempt.dispatch_ordinal, attempt.possible_admissions)))
}

#[test]
fn pending_dispatch_requires_both_hashes_of_the_sole_original_attempt() -> Result<()> {
    let hash = [1; 32];
    let mut attempt = TransactionAttemptV1 {
        ordinal: 1,
        identity: Some(TransactionIdentityV1 {
            signed_transaction_hash: hash,
            entrypoint_hash: hash,
        }),
        dispatch_ordinal: 0,
        possible_admissions: 0,
        evidence: None,
    };
    assert_eq!(
        pending_dispatch(std::slice::from_ref(&attempt), hash)?,
        None
    );
    attempt.dispatch_ordinal = 1;
    assert_eq!(
        pending_dispatch(std::slice::from_ref(&attempt), hash)?,
        None,
        "the first dispatch intent is insufficient to pause the service"
    );
    attempt.possible_admissions = 2;
    assert!(pending_dispatch(std::slice::from_ref(&attempt), hash).is_err());
    attempt.possible_admissions = 1;
    assert_eq!(
        pending_dispatch(std::slice::from_ref(&attempt), hash)?,
        Some((1, 1))
    );
    attempt.dispatch_ordinal = 2;
    assert_eq!(
        pending_dispatch(std::slice::from_ref(&attempt), hash)?,
        Some((2, 1)),
        "an earlier possible admission survives a later dispatch intent"
    );
    assert!(pending_dispatch(&[], hash).is_err());
    assert!(pending_dispatch(&[attempt.clone(), attempt.clone()], hash).is_err());
    attempt.identity.as_mut().unwrap().signed_transaction_hash = [2; 32];
    assert!(pending_dispatch(std::slice::from_ref(&attempt), hash).is_err());
    attempt.identity.as_mut().unwrap().signed_transaction_hash = hash;
    attempt.identity.as_mut().unwrap().entrypoint_hash = [2; 32];
    assert!(pending_dispatch(&[attempt], hash).is_err());
    Ok(())
}

// Local journal entries describe the relay's attempts. Only the bank's
// certified history establishes execution.
fn visit_operations(
    exchange: &amx::Exchange,
    mut visit: impl FnMut(u64, &TransactionOperationV1) -> Result<()>,
) -> Result<()> {
    let directory = exchange.custody.as_path().join("workflow-0");
    let mut count = 0;
    for row in fs::read_dir(directory)? {
        count += 1;
        ensure!(
            count <= 128,
            "fixture journal inspection exceeds finite workflow bound"
        );
        let row = row?;
        if !row.file_type()?.is_dir() {
            continue;
        }
        let path = row.path().join("journal");
        if !path.try_exists()? {
            continue;
        }
        ensure!(fs::metadata(&path)?.len() <= MAX_WORKFLOW_JOURNAL_BYTES_V1 as u64);
        let journal = WorkflowJournalV1::decode_record(&fs::read(path)?)?;
        for step in &journal.steps {
            let Some(operation) = &step.transaction else {
                continue;
            };
            visit(journal.sequence, operation)?;
        }
    }
    Ok(())
}

fn checked_carrier(
    exchange: &amx::Exchange,
    tx: [u8; 32],
    kind: PendingKind,
    bytes: &[u8],
) -> Result<Option<(SignedTransaction, u128)>> {
    let signed = SignedTransaction::decode_all_versioned(bytes)?;
    if signed.network_id() != Some(&exchange.roots[2].network.network_id()) {
        return Ok(None);
    }
    let Executable::Instructions(instructions) = signed.instructions() else {
        return Ok(None);
    };
    if instructions.len() != 1 {
        return Ok(None);
    }
    let instruction = instructions[0].as_any();
    let signer = match kind {
        PendingKind::Prepare => {
            let Some(prepare) = instruction.downcast_ref::<PrepareAmxV1>() else {
                return Ok(None);
            };
            if prepare.transaction.id()? != tx {
                return Ok(None);
            }
            amx::relay(2)
        }
        PendingKind::Settle => {
            let Some(settle) = instruction.downcast_ref::<SettleAmxV1>() else {
                return Ok(None);
            };
            if !matches!(&settle.decision.record, AmxRecordV1::Decision(value) if value.tx == tx) {
                return Ok(None);
            }
            amx::recovery(2)
        }
    };
    ensure!(signed.authority() == &amx::account(&signer));
    signed.verify_signature()?;
    let expires_at_ms = signed
        .time_to_live()
        .and_then(|ttl| signed.creation_time().checked_add(ttl))
        .ok_or_else(|| eyre!("missing or unrepresentable signed rotation lifetime"))?
        .as_millis();
    Ok(Some((signed, expires_at_ms)))
}

fn pending_carrier(
    exchange: &amx::Exchange,
    tx: [u8; 32],
    kind: PendingKind,
) -> Result<Option<PendingCarrier>> {
    let mut seen = false;
    let mut selected = None;
    visit_operations(exchange, |sequence, operation| {
        let Some(bytes) = &operation.signed_transaction else {
            return Ok(());
        };
        let Some((signed, expires_at_ms)) = checked_carrier(exchange, tx, kind, bytes)? else {
            return Ok(());
        };
        ensure!(!seen, "one source-bound pending carrier journal expected");
        seen = true;
        let hash = Hash::from(signed.try_hash_as_entrypoint()?);
        if let Some((dispatches, possible_admissions)) =
            pending_dispatch(&operation.attempts, *hash.as_ref())?
        {
            selected = Some(PendingCarrier {
                signed,
                bytes: bytes.clone(),
                dispatches,
                possible_admissions,
                sequence,
                state: operation.state,
                expires_at_ms,
            });
        }
        Ok(())
    })?;
    Ok(selected)
}

// Follow the original identity even if the relay closed it and opened a
// replacement. A closed or unsigned slot has no current wire to inspect.
// Emit only counters, enums and comparisons. Evidence detail is arbitrary text.
pub(super) fn settle_diagnostic(
    exchange: &amx::Exchange,
    tx: [u8; 32],
    original: &PendingCarrier,
) -> Result<Option<String>> {
    let hash = Hash::from(original.try_hash_as_entrypoint()?);
    let identity = external_identity(*hash.as_ref());
    let mut selected = None;
    visit_operations(exchange, |sequence, operation| {
        if operation.attempts.first().and_then(|first| first.identity) != Some(identity) {
            return Ok(());
        }
        ensure!(
            selected.is_none(),
            "multiple journals for the original Settle"
        );
        let deadline = if let Some(bytes) = &operation.signed_transaction {
            let (signed, deadline) = checked_carrier(exchange, tx, PendingKind::Settle, bytes)?
                .ok_or_else(|| eyre!("unexpected Settle wire"))?;
            let current = Hash::from(signed.try_hash_as_entrypoint()?);
            ensure!(operation.current_identity() == Some(external_identity(*current.as_ref())));
            Some(deadline)
        } else {
            None
        };
        selected = Some(settle_summary(
            sequence,
            operation,
            &original.bytes,
            deadline,
        )?);
        Ok(())
    })?;
    Ok(selected)
}

fn settle_summary(
    sequence: u64,
    operation: &TransactionOperationV1,
    original: &[u8],
    deadline: Option<u128>,
) -> Result<String> {
    let [first, rest @ ..] = operation.attempts.as_slice() else {
        return Err(eyre!("missing original Settle attempt"));
    };
    let current = rest.last().unwrap_or(first);
    let original_evidence = first.evidence.as_ref().map(|evidence| evidence.kind);
    let same_wire = operation
        .signed_transaction
        .as_deref()
        .map(|wire| wire == original);
    Ok(format!(
        "attempt={} replacement={} original_evidence={original_evidence:?} same_wire={same_wire:?} dispatches={} possible_admissions={} state={:?} sequence={sequence} signed_deadline_ms={deadline:?}",
        current.ordinal,
        current.ordinal > 1,
        current.dispatch_ordinal,
        current.possible_admissions,
        operation.state
    ))
}

#[test]
fn settle_timeout_identifies_a_replacement_without_logging_wire_or_details() -> Result<()> {
    use iroha::workflow::{AttemptEvidenceKindV1, AttemptEvidenceV1, TransactionStateV1};
    let mut operation = TransactionOperationV1 {
        state: TransactionStateV1::Prepared,
        attempts: vec![
            TransactionAttemptV1 {
                ordinal: 1,
                identity: Some(external_identity([1; 32])),
                dispatch_ordinal: 1,
                possible_admissions: 1,
                evidence: Some(AttemptEvidenceV1 {
                    kind: AttemptEvidenceKindV1::LedgerExpired,
                    block_height: None,
                    detail: "private evidence".into(),
                }),
            },
            TransactionAttemptV1 {
                ordinal: 2,
                identity: None,
                dispatch_ordinal: 0,
                possible_admissions: 0,
                evidence: None,
            },
        ],
        signed_transaction: None,
        unsigned_payload: None,
    };
    let original = b"original";
    let unsigned = settle_summary(12, &operation, original, None)?;
    assert!(unsigned.contains("attempt=2 replacement=true original_evidence=Some(LedgerExpired)"));
    assert!(unsigned.contains("same_wire=None"));
    assert!(!unsigned.contains("private evidence"));

    operation.state = TransactionStateV1::Signed;
    operation.attempts[1].identity = Some(external_identity([2; 32]));
    operation.signed_transaction = Some(b"private wire".to_vec());
    let signed = settle_summary(13, &operation, original, Some(19))?;
    assert_eq!(
        signed,
        "attempt=2 replacement=true original_evidence=Some(LedgerExpired) same_wire=Some(false) dispatches=0 possible_admissions=0 state=Signed sequence=13 signed_deadline_ms=Some(19)"
    );
    assert!(pending_dispatch(&operation.attempts, [2; 32]).is_err());
    Ok(())
}

fn await_pending_dispatch<T>(
    deadline: Instant,
    mut read: impl FnMut() -> Result<Option<T>>,
) -> Result<T> {
    while Instant::now() < deadline {
        if let Some(carrier) = read()? {
            ensure!(
                Instant::now() < deadline,
                "late pending dispatch observation"
            );
            return Ok(carrier);
        }
        std::thread::sleep(POLL.min(deadline.saturating_duration_since(Instant::now())));
    }
    Err(eyre!(
        "missing original dispatch at the observation deadline"
    ))
}

#[test]
fn pending_read_refuses_expiry_and_never_retries_a_journal_error() -> Result<()> {
    assert!(await_pending_dispatch::<()>(Instant::now(), || panic!("expired read")).is_err());
    let mut reads = 0;
    let failure = await_pending_dispatch::<()>(Instant::now() + WAIT, || {
        reads += 1;
        Err(eyre!("invalid journal"))
    });
    assert_eq!(failure.unwrap_err().to_string(), "invalid journal");
    assert_eq!(reads, 1);
    assert_eq!(
        await_pending_dispatch(Instant::now() + WAIT, || Ok(Some(4)))?,
        4
    );
    Ok(())
}

/// Stop the actual service before normal bounded retries are exhausted. This is
/// explicit P0 test isolation, not a protocol or autonomous-liveness claim.
pub(super) fn pause_with_pending(
    exchange: &amx::Exchange,
    tx: [u8; 32],
    kind: PendingKind,
) -> Result<PendingCarrier> {
    let deadline = Instant::now() + WAIT;
    let dispatched = await_pending_dispatch(deadline, || pending_carrier(exchange, tx, kind))?;
    exchange
        .runtime
        .block_on(exchange.roots[0].pause_service())?;
    let carrier = pending_carrier(exchange, tx, kind)?
        .ok_or_else(|| eyre!("original dispatch absent after relay pause"))?;
    ensure!(
        carrier.bytes == dispatched.bytes,
        "relay pause replaced the original carrier"
    );
    ensure!(
        carrier.dispatches < iroha::workflow::contract::MAX_DISPATCHES_PER_IDENTITY_V1,
        "setup exhausted the original eight-dispatch bound before deliberate pause"
    );
    require_live_carrier(&exchange.roots[2], &carrier)?;
    Ok(carrier)
}

pub(super) fn assert_preserved(
    exchange: &amx::Exchange,
    tx: [u8; 32],
    kind: PendingKind,
    original: &PendingCarrier,
) -> Result<()> {
    let actual = pending_carrier(exchange, tx, kind)?
        .ok_or_else(|| eyre!("original dispatch absent while relay paused"))?;
    ensure!(
        actual.bytes == original.bytes
            && actual.dispatches == original.dispatches
            && actual.possible_admissions == original.possible_admissions
            && actual.state == original.state
            && actual.sequence == original.sequence
            && actual.expires_at_ms == original.expires_at_ms,
        "deliberate pause must preserve the signed wire, lifetime and exact admission journal"
    );
    require_live_carrier(&exchange.roots[2], &actual)
}

pub(super) fn require_live_carrier(root: &amx::Root, carrier: &SignedTransaction) -> Result<()> {
    let ttl = carrier
        .time_to_live()
        .ok_or_else(|| eyre!("rotation carrier needs finite original TTL"))?;
    let selected = authenticate_signed_genesis_v1(&root.genesis_wire, &root.pins)?;
    let max = selected
        .block()
        .external_transactions()
        .flat_map(|signed| match signed.instructions() {
            Executable::Instructions(instructions) => instructions.iter(),
            _ => panic!("signed genesis must retain original instruction parameters"),
        })
        .filter_map(|instruction| instruction.as_any().downcast_ref::<SetParameter>())
        .filter_map(|instruction| match instruction.inner() {
            Parameter::Transaction(
                iroha_data_model::parameter::system::TransactionParameter::MaxTimeToLiveMs(value),
            ) => Some(value.get()),
            _ => None,
        })
        .collect::<Vec<_>>();
    ensure!(
        max.len() == 1 && ttl.as_millis() <= u128::from(max[0]),
        "original finite TTL must fit signed genesis policy"
    );
    let expires = carrier
        .creation_time()
        .checked_add(ttl)
        .ok_or_else(|| eyre!("carrier expiry overflow"))?;
    ensure!(
        u128::from(amx::now_ms()?) < expires.as_millis(),
        "rotation setup exhausted original carrier TTL; do not replace an ambiguous identity"
    );
    Ok(())
}

fn verify_carrier_fee_limit(intent: &FeePaymentIntent, amount: &Quantity) -> Result<()> {
    let [limit] = intent.charge_limits() else {
        return Err(eyre!("expected the single signed bank relay fee limit"));
    };
    ensure!(
        intent == &amx::fee_intent() && !amount.is_zero() && amount <= &limit.max_amount,
        "bank carrier funding exceeds or differs from its original route authorization"
    );
    Ok(())
}

#[test]
fn bank_funding_requires_the_original_fee_asset_and_exact_signed_maximum() -> Result<()> {
    use iroha_data_model::transaction::{FeeChargeKind, FeeChargeLimit};

    let intent = amx::fee_intent();
    let amount = &intent.charge_limits()[0].max_amount;
    verify_carrier_fee_limit(&intent, amount)?;
    let greater = amount.checked_add(&Quantity::from(1_u32))?;
    assert!(verify_carrier_fee_limit(&intent, &greater).is_err());
    assert!(verify_carrier_fee_limit(&intent, &Quantity::zero()).is_err());
    for limits in [
        vec![],
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            amx::currency(1),
            amount.clone(),
        )],
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            amx::fee_asset(),
            greater,
        )],
    ] {
        assert!(
            verify_carrier_fee_limit(&FeePaymentIntent::authority(limits, None), amount).is_err()
        );
    }
    Ok(())
}

/// Compute funding from the original signed immutable policy and the actual
/// native gas owner. It grants no execution authority; the later receipt and
/// authenticated zero balance must prove this exact amount was charged.
pub(super) fn native_carrier_fee(
    root: &amx::Root,
    carrier: &SignedTransaction,
) -> Result<Quantity> {
    let selected = authenticate_signed_genesis_v1(&root.genesis_wire, &root.pins)?;
    let mut policies = Vec::new();
    let Executable::Instructions(instructions) = carrier.instructions() else {
        return Err(eyre!("original AMX instructions absent"));
    };
    ensure!(
        instructions.len() == 1,
        "expected one native AMX instruction"
    );
    let relay = if instructions[0].as_any().is::<PrepareAmxV1>() {
        amx::relay(root.index)
    } else {
        ensure!(instructions[0].as_any().is::<SettleAmxV1>());
        amx::recovery(root.index)
    };
    let controller =
        iroha_data_model::account::AccountController::single(relay.public_key().clone());
    ensure!(
        carrier.authority() == &amx::account(&relay),
        "unexpected rotation fee payer"
    );
    let mut registered = false;
    for signed in selected.block().external_transactions() {
        let Executable::Instructions(instructions) = signed.instructions() else {
            return Err(eyre!("non-instruction genesis"));
        };
        for instruction in instructions {
            if let Some(iroha_data_model::isi::RegisterBox::Account(registration)) = instruction
                .as_any()
                .downcast_ref::<iroha_data_model::isi::RegisterBox>()
                && &registration.object.id == carrier.authority()
            {
                ensure!(
                    !registered && registration.object.controller() == Some(&controller),
                    "rotation relay requires its unique matching controller in signed genesis"
                );
                registered = true;
            }
            let Some(set) = instruction.as_any().downcast_ref::<SetParameter>() else {
                continue;
            };
            let Parameter::Custom(parameter) = set.inner() else {
                continue;
            };
            if parameter.id() == &iroha_data_model::block::consensus::RootFeePolicy::parameter_id()
            {
                policies.push(
                    iroha_data_model::block::consensus::RootFeePolicy::from_custom_parameter(
                        parameter,
                    )?,
                );
            }
        }
    }
    // Exact metering requires the controller of each separate signer in H1.
    ensure!(
        registered,
        "rotation relay registration absent from signed genesis"
    );
    ensure!(
        policies.len() == 1,
        "one original immutable private fee policy required"
    );
    let policy = &policies[0];
    let scope = &selected.metadata().sumeragi_context.root_scope;
    ensure!(
        *scope == root.scope
            && matches!(
                scope,
                iroha_data_model::block::consensus::SumeragiRootScope::Dataspace { .. }
            ),
        "original private fee policy must belong to the pinned bank root"
    );
    policy
        .validate_for_scope(scope)
        .map_err(|error| eyre!("original root fee policy is invalid for its scope: {error:?}"))?;
    ensure!(policy.fee_asset_id == amx::fee_asset() && policy.per_byte_fee.is_zero());
    // These native AMX ISIs do not consult confidential proof schedules. Use the
    // production meter, not a duplicated gas constant.
    let gas = iroha_core::gas::meter_instructions(
        instructions.as_ref(),
        &iroha_core::gas::DEFAULT_ZK_GAS,
    )
    .map_err(|error| eyre!("native gas metering refused the original AMX carrier: {error:?}"))?;
    let instruction_charge =
        policy
            .per_instruction_fee
            .try_mul_decimal(&iroha_primitives::numeric::Numeric::from(
                instructions.len() as u64,
            ))?;
    let gas_charge = policy
        .per_gas_unit_fee
        .try_mul_decimal(&iroha_primitives::numeric::Numeric::from(gas))?;
    let amount = policy
        .base_fee
        .checked_add(&instruction_charge)?
        .checked_add(&gas_charge)?;
    verify_carrier_fee_limit(carrier.fee_payment_intent(), &amount)?;
    Ok(amount)
}

/// A separately authorized replay pays its own fee and must be certified rejected
/// for retired/settled authority, preserving the first successful monetary effect.
pub(super) fn rejected_replay(
    exchange: &amx::Exchange,
    original: &SignedTransaction,
) -> Result<amx::CarrierReceipt> {
    let root = &exchange.roots[2];
    let client = root.client(&amx::recovery(2));
    let account = client.account_client();
    let Executable::Instructions(instructions) = original.instructions() else {
        return Err(eyre!("original native input absent"));
    };
    let payload = account.prepare_transaction(iroha::client::AccountTransactionDraft::new(
        instructions.iter().cloned().collect::<Vec<_>>(),
        amx::fee_intent(),
        Metadata::default(),
    ))?;
    let replay = account.sign_transaction(payload)?;
    let expected_fee = native_carrier_fee(root, original)?;
    verify_carrier_fee_limit(replay.fee_payment_intent(), &expected_fee)?;
    ensure!(
        replay.hash() != original.hash(),
        "replay control needs its separately signed carrier"
    );
    let wire = Hash::new(replay.encode_wire_v1()?);
    exchange.runtime.block_on(async {
        account.submit_transaction(&replay).await?;
        let mut verifier = root.verifier()?;
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let height = crate::status_poll::read_until(deadline, || async {
                client.client().status().get().await.map_err(Into::into)
            }).await?.blocks;
            ensure!(height <= 128);
            for at in verifier.authenticated_height().unwrap_or(0) + 1..=height {
                let proof = committee_observation_until(
                    deadline.into_std(),
                    amx::finality_proof(client.client(), at, root.scope),
                )
                .await??;
                let block = verifier.verify(&proof)?;
                for (index, entry) in block.block().network_entrypoints().enumerate() {
                    let TransactionEntrypoint::External(signed) = entry else { continue; };
                    if signed.hash() != replay.hash() { continue; }
                    ensure!(Hash::new(signed.encode_wire_v1()?) == wire,
                        "the rejected replay must retain its complete signed authorization");
                    let evidence = amx::proofs::evidence(block.block(), index.try_into()?)?;
                    block.verify_transaction_execution(&root.network.network_id(), &evidence)?;
                    let error = evidence.output.result().as_ref().err().ok_or_else(|| eyre!("already settled old decision was applied again"))?;
                    // A rejection displays only its outer layer ("Validation failed"); the
                    // decision-authority cause is nested below `InstructionFailed`.
                    use iroha_data_model::block::execution_output::TransactionRejectionRef;
                    let outermost: &dyn std::error::Error = match error {
                        TransactionRejectionRef::Baseline(reason) => reason,
                        TransactionRejectionRef::C10(reason) => reason,
                    };
                    let detail = std::iter::successors(Some(outermost), |cause| cause.source())
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(": ");
                    ensure!(detail.contains("certified epoch 0 is not tracked") || detail.contains("transaction was already settled"),
                        "replay must fail for retired/settled decision authority, not unrelated fee/clock rejection: {detail}");
                    let fee = evidence.output.result().nexus_fee_receipt().ok_or_else(|| eyre!("replay fee receipt absent"))?;
                    fee.validate_for_network_input(&evidence.entrypoint, at).map_err(|error| eyre!(error))?;
                    ensure!(fee.fee_amount == expected_fee && fee.fee_asset_id == amx::fee_asset());
                    return bank_scan_result(deadline, root.index, amx::CarrierReceipt {
                        height: at,
                        hash: signed.hash(),
                        wire,
                    });
                }
            }
            ensure!(tokio::time::Instant::now() < deadline, "original replay outcome remains unresolved");
            tokio::time::sleep_until((tokio::time::Instant::now() + POLL).min(deadline)).await;
        }
    })
}
