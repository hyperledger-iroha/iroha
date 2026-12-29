//! A real bank refusal delayed by loss of the Global quorum and relay restarts.

use super::*;
use iroha::workflow::{
    TransactionStateV1, WorkflowJournalV1, contract::MAX_WORKFLOW_JOURNAL_BYTES_V1,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    isi::{
        Grant, Revoke,
        sumeragi_amx::{PrepareAmxV1, RelayAmxPreparedV1},
    },
    sumeragi_amx::{AmxRecordV1, AmxTransferLegV1, AmxVoteV1},
    transaction::{Executable, SignedTransaction, TransactionBuilder, TransactionPayload},
};
use iroha_version::codec::DecodeVersioned as _;
use std::{fs, time::Duration};

#[path = "delayed.rs"]
mod delayed;

// Inspect one bounded record at a time. The service publishes records atomically.
fn visit_journals(
    exchange: &Exchange,
    root: usize,
    mut visit: impl FnMut(WorkflowJournalV1) -> Result<()>,
) -> Result<()> {
    let directory = exchange.custody.join(format!("workflow-{root}"));
    for (index, entry) in fs::read_dir(directory)?.enumerate() {
        ensure!(index < 128, "unexpected number of bank workflows");
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let path = entry.path().join("journal");
        if !path.try_exists()? {
            continue;
        }
        ensure!(fs::metadata(&path)?.len() <= MAX_WORKFLOW_JOURNAL_BYTES_V1 as u64);
        visit(WorkflowJournalV1::decode_record(&fs::read(path)?)?)?;
    }
    Ok(())
}

fn verify_signed_carrier(
    destination: &Root,
    bytes: &[u8],
    attempt: &iroha::workflow::TransactionAttemptV1,
) -> Result<SignedTransaction> {
    let signed = SignedTransaction::decode_all_versioned(bytes)?;
    signed.verify_signature()?;
    let identity = attempt
        .identity
        .ok_or_else(|| eyre!("missing carrier identity"))?;
    ensure!(identity.signed_transaction_hash == *Hash::from(signed.hash()).as_ref());
    ensure!(identity.entrypoint_hash == *Hash::from(signed.hash_as_entrypoint()).as_ref());
    ensure!(signed.encode_wire_v1()? == bytes);
    ensure!(signed.network_id() == Some(&destination.network.network_id()));
    ensure!(signed.authority() == &account(&relay(destination.index)));
    ensure!(signed.fee_payment_intent() == &fee_intent());
    Ok(signed)
}

fn verify_refusal(
    exchange: &Exchange,
    tx: [u8; 32],
    bytes: &[u8],
    attempt: &iroha::workflow::TransactionAttemptV1,
) -> Result<SignedTransaction> {
    let signed = verify_signed_carrier(&exchange.roots[0], bytes, attempt)?;
    let Executable::Instructions(instructions) = signed.instructions() else {
        return Err(eyre!("expected native bank refusal"));
    };
    ensure!(instructions.len() == 1);
    let vote = instructions[0]
        .as_any()
        .downcast_ref::<RelayAmxPreparedV1>()
        .ok_or_else(|| eyre!("expected a Prepared proof"))?;
    ensure!(matches!(&vote.proof.record, AmxRecordV1::Prepared(prepared)
        if prepared.tx == tx && prepared.participant == DATASPACES[1]
            && prepared.vote == AmxVoteV1::No));
    Ok(signed)
}

// Bank B has exactly one outbound obligation. Its journal identifies the
// interrupted dispatch. Only independently verified Global execution can close it.
fn pending_refusal(
    exchange: &Exchange,
    tx: [u8; 32],
) -> Result<Option<(Vec<u8>, HashOf<SignedTransaction>)>> {
    let mut retained = None;
    visit_journals(exchange, 2, |journal| {
        for operation in journal
            .steps
            .iter()
            .filter_map(|step| step.transaction.as_ref())
        {
            let Some(bytes) = &operation.signed_transaction else {
                continue;
            };
            let [attempt] = operation.attempts.as_slice() else {
                return Err(eyre!(
                    "an unresolved refusal acquired a replacement identity"
                ));
            };
            ensure!(attempt.evidence.is_none());
            // The ordinal is durable before I/O. Wait for an accepted or
            // ambiguous dispatch so a merely signed request cannot satisfy this cut.
            if attempt.possible_admissions == 0 {
                continue;
            }
            let signed = verify_refusal(exchange, tx, bytes, attempt)?;
            ensure!(retained.is_none(), "duplicate bank refusal journal");
            retained = Some((bytes.clone(), signed.hash()));
        }
        Ok(())
    })?;
    Ok(retained)
}

// A missing journal would only prove that the service had not yet reached B.
// Require the exact original funded Prepare in unsigned custody, with no prior attempt.
fn unsigned_prepare(exchange: &Exchange, tx: [u8; 32]) -> Result<Option<Hash>> {
    let mut retained = None;
    visit_journals(exchange, 0, |journal| {
        for operation in journal
            .steps
            .iter()
            .filter_map(|step| step.transaction.as_ref())
        {
            let Some(bytes) = &operation.unsigned_payload else {
                continue;
            };
            let payload: TransactionPayload = norito::decode_canonical(bytes)?;
            if payload.network_id() != Some(&exchange.roots[2].network.network_id()) {
                continue;
            }
            let Executable::Instructions(instructions) = payload.instructions() else {
                return Err(eyre!("expected a native Prepare"));
            };
            ensure!(instructions.len() == 1);
            let prepare = instructions[0]
                .as_any()
                .downcast_ref::<PrepareAmxV1>()
                .ok_or_else(|| eyre!("unexpected unsigned operation for bank B"))?;
            ensure!(prepare.transaction.id()? == tx && prepare.dataspace == DATASPACES[1]);
            ensure!(payload.authority() == &account(&relay(2)));
            ensure!(payload.fee_payment_intent() == &fee_intent());
            ensure!(operation.state == TransactionStateV1::ReadyToSign);
            ensure!(operation.signed_transaction.is_none());
            ensure!(matches!(operation.attempts.as_slice(), [only]
                if only.identity.is_none() && only.dispatch_ordinal == 0 && only.possible_admissions == 0));
            ensure!(retained.is_none(), "duplicate unsigned bank Prepare");
            retained = Some(Hash::from(
                TransactionBuilder::from_payload(payload)?.hash_as_entrypoint(),
            ));
        }
        Ok(())
    })?;
    Ok(retained)
}

#[test]
#[ignore = "12 validators across 3 roots; needs three isolated network permits and --test-threads=1"]
fn revoked_before_signing_preserves_unsigned_prepare_until_exact_owner_regrant() -> Result<()> {
    let exchange = Exchange::start(InitialRelays::Banks)?;
    run_revocation(&exchange)
}

#[inline(never)]
fn run_revocation(exchange: &Exchange) -> Result<()> {
    let global = &exchange.roots[0];
    let bank = &exchange.roots[2];
    let (transaction, approvals) = exchange.begin(VOTED_DECISION_EXPIRY_SECS, 0xA5, false)?;
    let tx = transaction.id()?;
    let mut changed = transaction.clone();
    changed.expires_at_ms -= 1;
    let mut replacement = approvals[1].clone();
    replacement.transaction_id = changed.id()?;
    ensure!(replacement.transaction_id != tx);
    let revoked = submit(
        bank,
        &payer(1),
        vec![
            Revoke::account_permission(approvals[1].permission()?, account(&relay(2))).into(),
            Grant::account_permission(replacement.permission()?, account(&relay(2))).into(),
        ],
        &exchange.runtime,
    )?;
    read_roles::verify_preserved_debit(bank, &replacement, &revoked, &exchange.runtime)?;

    // The original grant was valid at Begin. On replay only A may prepare.
    exchange.runtime.block_on(global.restart_all())?;
    exchange.wait_for_first_escrow(&transaction, &approvals[0])?;
    exchange.global_progress(&transaction, GlobalProgress::FirstYes)?;
    let original = exchange.runtime.block_on(async {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        let hash = tokio::time::timeout_at(deadline, async {
            loop {
                if let Some(hash) = unsigned_prepare(exchange, tx)? {
                    return Ok::<_, eyre::Report>(hash);
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        })
        .await??;
        // ReadyToSign is persisted before asking the signer. Leave the relay
        // running across retries so a transient pre-sign cut cannot pass.
        let revoked_height = revoked.height();
        crate::status_poll::observe_idle_until(
            deadline,
            Duration::from_secs(3),
            |until| async move {
                ensure!(unsigned_prepare(exchange, tx)? == Some(hash));
                for peer in bank.network.validators() {
                    let status = crate::status_poll::read_until(until, || peer.status()).await?;
                    ensure!(status.blocks == revoked_height);
                }
                Ok(())
            },
        )
        .await?;
        Ok::<_, eyre::Report>(hash)
    })?;
    exchange.runtime.block_on(global.pause_service())?;
    ensure!(unsigned_prepare(exchange, tx)? == Some(original));
    read_roles::verify_preserved_debit(bank, &replacement, &revoked, &exchange.runtime)?;
    submit(
        bank,
        &payer(1),
        vec![
            Revoke::account_permission(replacement.permission()?, account(&relay(2))).into(),
            Grant::account_permission(approvals[1].permission()?, account(&relay(2))).into(),
        ],
        &exchange.runtime,
    )?;
    exchange.runtime.block_on(global.restart_service())?;
    let settled = exchange.observe(&transaction, &approvals, AmxOutcomeV1::Commit, [true; 2])?;
    ensure!(
        settled.preparations[1].is_some_and(|receipt| Hash::from(receipt.hash) == original),
        "regrant must resume the original unsigned Prepare"
    );
    let heights = exchange.quiescent_fee_heights()?;
    exchange.assert_no_background_blocks(heights)
}

fn interrupt_refusal(exchange: &Exchange, tx: [u8; 32], yes_height: u64) -> Result<Vec<u8>> {
    let global = &exchange.roots[0].network;
    let destination = exchange.roots[0].client(&relay(0));
    let bank = &exchange.roots[2];
    exchange.runtime.block_on(async {
        global.ensure_blocks(yes_height).await?;
        for peer in &global.validators()[2..] {
            peer.shutdown().await;
        }
        // Bank B reconstructs its vote from its own certified tip. Leave the
        // actual destination endpoint available but only two Global voters live.
        bank.restart_all().await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        // An ambiguous dispatch may never have reached the destination. Query the
        // actual ingress peer, without Global fanout to the two stopped validators.
        // Torii rechecks cached Queued hints against this peer's live pending queue.
        let local = destination
            .client()
            .with_request_deadline(deadline.into_std());
        let original = tokio::time::timeout_at(deadline, async {
            loop {
                if let Some((bytes, hash)) = pending_refusal(exchange, tx)?
                    && let Some(hint) = local.fetch_transaction_status_response_local(hash).await?
                {
                    ensure!(
                        hint.status.kind == "Queued"
                            && matches!(hint.resolved_from.as_str(), "queue" | "cache"),
                        "the exact refusal must remain queued without a Global quorum"
                    );
                    return Ok::<_, eyre::Report>((bytes, hash));
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        })
        .await
        .map_err(|_| eyre!("the Global ingress peer never queued the signed bank refusal"))??;
        bank.pause_service().await?;
        ensure!(pending_refusal(exchange, tx)?.as_ref() == Some(&original));
        crate::status_poll::observe_idle_until(
            deadline,
            Duration::from_secs(3),
            |until| async move {
                for peer in &global.validators()[..2] {
                    ensure!(
                        crate::status_poll::read_until(until, || peer.status())
                            .await?
                            .blocks
                            == yes_height,
                        "two Global voters must not decide the refusal"
                    );
                }
                Ok(())
            },
        )
        .await?;
        Ok(original.0)
    })
}

#[test]
#[ignore = "12 validators across 3 roots; needs three isolated network permits and --test-threads=1"]
fn bank_refusal_survives_quorum_loss_and_delayed_abort_after_owner_revocation() -> Result<()> {
    let exchange = Exchange::start(InitialRelays::Deferred)?;
    run_refusal(&exchange, None)
}

// Keep proof temporaries off the ordinary stack during native root construction.
#[inline(never)]
fn run_refusal(exchange: &Exchange, pressure: Option<delayed::Restricted>) -> Result<()> {
    let [global, first, second] = exchange.roots.as_slice() else {
        return Err(eyre!("expected Global and two independent bank roots"));
    };
    let (mut transaction, mut approvals) = exchange.intent(VOTED_DECISION_EXPIRY_SECS, 0xA4)?;
    // Exact consent is present at both banks. Only B's principal is insufficient.
    let mut leg: AmxTransferLegV1 = norito::decode_canonical(&transaction.legs[1].payload)?;
    leg.amount = (PRINCIPAL + 1).into();
    transaction.legs[1].payload = norito::encode_canonical(&leg)?;
    let tx = transaction.id()?;
    for approval in &mut approvals {
        approval.transaction_id = tx;
    }
    exchange.submit_begin(&transaction, &approvals, false)?;
    // The deferred source cannot sign until the actual destination is constrained.
    // A's only post-genesis work so far is its original owner grant at H2.
    let prepare = if pressure == Some(delayed::Restricted::Prepare) {
        let original = delayed::interrupt(exchange, tx, 2, delayed::Restricted::Prepare)?;
        exchange.runtime.block_on(first.network.shutdown());
        exchange
            .runtime
            .block_on(first.restart_stopped_from(2, &toml::Table::new()))?;
        exchange.runtime.block_on(global.restart_service())?;
        Some(original)
    } else {
        exchange.runtime.block_on(global.restart_all())?;
        None
    };
    let prepared = exchange.check_first_escrow(&transaction, &approvals[0], |observer| {
        prepare
            .as_ref()
            .map(|original| original.verify_prepare(exchange, observer))
            .transpose()
    })?;
    // H1 genesis, H2 owner grant, H3 autonomous Prepare. The No itself is
    // checked below in the signed journal and its exact certified execution.
    exchange.runtime.block_on(second.network.ensure_blocks(3))?;
    exchange.runtime.block_on(global.pause_service())?;
    exchange.runtime.block_on(first.restart_all())?;
    let yes = exchange.global_progress(&transaction, GlobalProgress::FirstYes)?;
    let delayed = (pressure == Some(delayed::Restricted::Vote))
        .then(|| delayed::interrupt(exchange, tx, yes.height(), delayed::Restricted::Vote))
        .transpose()?;
    let original = match &delayed {
        Some(carrier) => &carrier.bytes,
        None => &interrupt_refusal(exchange, tx, yes.height())?,
    };

    // A continues to finalize independently. Replace consent with different
    // terms while Global cannot decide. The new permission's only use below is
    // to read the same certified World cut as the principal and escrow rows.
    let mut changed = transaction.clone();
    changed.deadline -= 1;
    let mut replacement = approvals[0].clone();
    replacement.transaction_id = changed.id()?;
    ensure!(replacement.transaction_id != tx);
    let revoked = submit(
        first,
        &payer(0),
        vec![
            Revoke::account_permission(approvals[0].permission()?, account(&relay(1))).into(),
            Grant::account_permission(replacement.permission()?, account(&relay(1))).into(),
        ],
        &exchange.runtime,
    )?;
    approvals[0] = replacement;
    read_roles::verify_preserved_debit(first, &approvals[0], &revoked, &exchange.runtime)?;
    exchange.wait_for_first_escrow(&transaction, &approvals[0])?;

    // Restart all Global peers without the service. Whether the original was
    // retained by a voter or retransmitted by B, the very same bytes must win.
    exchange.runtime.block_on(global.network.shutdown());
    exchange
        .runtime
        .block_on(global.restart_stopped_from(yes.height(), &toml::Table::new()))?;
    exchange.runtime.block_on(second.restart_service())?;
    let refusal = exchange.global_progress(&transaction, GlobalProgress::Refusal(original))?;
    ensure!(refusal.height() == yes.height() + 1);
    if let Some(carrier) = &delayed {
        ensure!(refusal.block().network_entrypoints().count() == 1);
        carrier.verify_closure(
            exchange,
            refusal.height(),
            refusal.header().creation_time_ms,
        )?;
    }
    let certificate = refusal
        .block()
        .commit_certificate()
        .ok_or_else(|| eyre!("missing certified refusal"))?;
    exchange.runtime.block_on(first.restart_all())?;
    read_roles::verify_preserved_debit(first, &approvals[0], &revoked, &exchange.runtime)?;
    exchange.wait_for_first_escrow(&transaction, &approvals[0])?;

    // Even the certified Global refusal did not release A's local escrow.
    // Only a subsequent bank-final Settle carrying this exact Abort can do so.
    exchange.runtime.block_on(global.restart_all())?;
    let settled = exchange.observe(&transaction, &approvals, AmxOutcomeV1::Abort, [true; 2])?;
    ensure!(settled.preparations.iter().all(Option::is_some));
    if let Some(original) = prepared {
        ensure!(
            settled.preparations[0] == Some(original),
            "Abort must refund the original funded Prepare"
        );
    }
    for decision in &settled.decisions {
        ensure!(
            decision
                .as_ref()
                .is_some_and(
                    |source| source.consensus_header == certificate.consensus_header()
                        && source.result_preimage == certificate.result_preimage()
                )
        );
    }
    let heights = exchange.quiescent_fee_heights()?;
    ensure!(heights[0] == refusal.height());
    for root in &exchange.roots {
        exchange.runtime.block_on(root.restart_all())?;
    }
    let restarted = exchange.observe(&transaction, &approvals, AmxOutcomeV1::Abort, [true; 2])?;
    ensure!(restarted == settled);
    exchange.audit_fees(heights)?;
    exchange.assert_no_background_blocks(heights)
}
