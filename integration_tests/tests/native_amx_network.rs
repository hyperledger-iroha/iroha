//! Paid autonomous independent-bank acceptance using the shared real-root harness.
use eyre::{Result, ensure, eyre};
use iroha_data_model::{sumeragi_amx::AmxOutcomeV1, transaction::TransactionEntrypoint::External};
#[cfg(unix)]
#[path = "native_amx_network/crashes.rs"]
mod crashes;
#[path = "support/native_amx_harness.rs"]
#[expect(
    dead_code,
    reason = "The AMX harness is shared with the committee-rotation test crate, which uses the rotation-only helpers."
)]
mod harness;
#[path = "native_amx_network/read_roles.rs"]
mod read_roles;
#[path = "native_amx_network/refusal.rs"]
mod refusal;
use harness::*;
#[test]
#[ignore = "12 validators across 3 roots; set IROHA_TEST_NETWORK_PARALLELISM=3 and use isolated permits with --test-threads=1"]
fn autonomous_two_bank_paid_pvp_survives_all_root_restart_without_successor_traffic() -> Result<()>
{
    // Bank B's signed H1 provisions exactly one Prepare. The authenticated fee
    // audit must prove an empty primary account and independently paid Settle.
    let exchange = Exchange::start_with_bank_funding(
        InitialRelays::All,
        [BankFeeProfile::Metered, BankFeeProfile::ExactPrepare],
    )?;
    let (transaction, approvals) = exchange.begin(VOTED_DECISION_EXPIRY_SECS, 0xA1, false)?;
    let first = exchange.observe(&transaction, &approvals, AmxOutcomeV1::Commit, [true; 2])?;
    let heights = exchange.quiescent_fee_heights()?;
    // A deliberately stale locator exercises the actual authenticated progress
    // path without submitting any successor transaction or changing the final cut.
    // Every root must authenticate its complete paid history before returning it.
    exchange.runtime.block_on(async {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
        for (root, height) in exchange.roots.iter().zip(heights) {
            ensure!(height > 2, "the paid exchange must follow bootstrap");
            let cut = Box::pin(fees::audit(root, height - 1, deadline)).await?;
            ensure!(
                cut == fees::FeeCut::Advanced { observed: height },
                "a stale fee locator must return the exact independently authenticated cut"
            );
        }
        Ok::<(), eyre::Report>(())
    })?;
    for root in &exchange.roots {
        exchange.runtime.block_on(root.restart_all())?;
    }
    let recovered = exchange.observe(&transaction, &approvals, AmxOutcomeV1::Commit, [true; 2])?;
    ensure!(
        first == recovered,
        "restart must reverify the exact original successful Prepare and Settle carriers"
    );
    exchange.audit_fees(heights)?;
    exchange.assert_no_background_blocks(heights)
}

#[test]
#[ignore = "12 validators across 3 roots; set IROHA_TEST_NETWORK_PARALLELISM=3 and use isolated permits with --test-threads=1"]
fn autonomous_final_silent_bank_aborts_after_relay_restart_and_releases_original_escrow()
-> Result<()> {
    let exchange = Exchange::start(InitialRelays::All)?;
    run_silent_bank_lifecycle(&exchange)
}

// Both proofs concern the same signed deadline but read independent roots.
// Keep the Global verifier on this thread and join the single bank reader on
// every outcome, including a refusal by either root.
fn read_escrow_and_yes<T>(
    escrow: impl FnOnce() -> Result<()> + Send,
    yes: impl FnOnce() -> Result<T>,
) -> Result<T> {
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new().spawn_scoped(scope, escrow)?;
        let result = yes();
        worker
            .join()
            .map_err(|_| eyre!("bank escrow reader panicked"))??;
        result
    })
}

#[test]
fn independent_escrow_and_yes_reads_overlap_and_require_both_proofs() {
    let timeout = std::time::Duration::from_secs(5);
    let (started, bank) = std::sync::mpsc::sync_channel(1);
    let (release, global) = std::sync::mpsc::sync_channel(1);
    let height = read_escrow_and_yes(
        move || {
            started.send(())?;
            global.recv_timeout(timeout)?;
            Ok(())
        },
        || {
            bank.recv_timeout(timeout)?;
            release.send(())?;
            Ok(4)
        },
    )
    .unwrap();
    assert_eq!(height, 4);
    assert!(read_escrow_and_yes(|| Err(eyre!("no escrow")), || Ok(4)).is_err());
    let mut joined = false;
    let result = read_escrow_and_yes(
        || {
            joined = true;
            Ok(())
        },
        || Err::<u64, _>(eyre!("no Yes")),
    );
    assert!(result.is_err());
    assert!(joined);
}

// Genesis validation runs on this test's default stack. Keep post-start proof and
// future temporaries out of its call stack while constructing the three roots.
#[inline(never)]
fn run_silent_bank_lifecycle(exchange: &Exchange) -> Result<()> {
    let (transaction, approvals) = exchange.begin(120, 0xA2, true)?;
    let yes = read_escrow_and_yes(
        || exchange.wait_for_first_escrow(&transaction, &approvals[0]),
        || exchange.global_progress(&transaction, GlobalProgress::FirstYes),
    )?;
    ensure!(
        now_ms()? < transaction.expires_at_ms,
        "setup exhausted signed expiry before restart"
    );
    let global_height = || -> Result<u64> {
        let client = exchange.roots[0].client(&relay(0));
        let status = exchange.runtime.block_on(crate::status_poll::read_once(
            client.client().torii_request_timeout(),
            || async { client.client().status().get().await.map_err(Into::into) },
        ))?;
        Ok(status.blocks)
    };
    let before = global_height()?;
    ensure!(
        before == yes.height() && before < transaction.deadline,
        "the certified first Yes must be the idle pre-expiry tip"
    );
    // The only Global relay is stopped and resumed from its durable State/archive/workflow
    // owners. No test thread submits Expire, Prepared, Settle, Log or an empty block.
    exchange.runtime.block_on(exchange.roots[0].restart_all())?;
    // Restart accepts a newer applied tip. Exclude an Expire that already ran
    // during shutdown or replay before observing the autonomous deadline.
    ensure!(
        global_height()? == before && now_ms()? < transaction.expires_at_ms,
        "Global must restart at the first Yes before signed expiry"
    );
    // Bank A independently verifies the Global Abort and its actual refund while
    // all four bank B validators remain stopped behind a configured delivery route.
    // Its stalled transport must not block the Global expiry or bank A's refund.
    // Restarting B supplies no ledger work; the same service delivers the original decision.
    let abort = exchange.observe(&transaction, &approvals, AmxOutcomeV1::Abort, [true, false])?;
    let expiry = exchange.global_progress(&transaction, GlobalProgress::Expiry)?;
    ensure!(
        expiry.height() == before + 1 && expiry.block().network_entrypoints().count() == 1,
        "Expire must be the only Global input in the next block after the first Yes"
    );
    let certificate = expiry
        .block()
        .commit_certificate()
        .ok_or_else(|| eyre!("actual Expire carrier has no certificate"))?;
    let original_abort = abort.decisions[0].as_ref().unwrap();
    ensure!(
        original_abort.consensus_header == certificate.consensus_header()
            && original_abort.result_preimage == certificate.result_preimage(),
        "the original certified Abort must be produced by the exact successful autonomous Expire carrier"
    );
    exchange.resume_second_bank()?;
    let resumed = exchange.observe(&transaction, &approvals, AmxOutcomeV1::Abort, [true; 2])?;
    ensure!(resumed.deliveries[0] == abort.deliveries[0]);
    ensure!(resumed.preparations[0] == abort.preparations[0]);
    ensure!(resumed.prepare_sources[0] == abort.prepare_sources[0]);
    ensure!(resumed.results[0] == abort.results[0] && resumed.fees[0] == abort.fees[0]);
    ensure!(
        resumed
            .decisions
            .iter()
            .all(|source| source.as_ref() == Some(original_abort))
    );
    // Wait for the original authorized work even if B received Abort first.
    // Global must have decided before B's late vote reached it.
    let source = resumed.prepare_sources[1].ok_or_else(|| eyre!("missing bank B Prepare"))?;
    let late = exchange.global_progress(&transaction, GlobalProgress::LateSecondVote(source))?;
    ensure!(
        late.height() > expiry.height(),
        "bank B voted before the certified expiry"
    );
    let after = exchange.quiescent_fee_heights()?;
    ensure!(
        after[0] < transaction.deadline,
        "certified time closure must decide before height expiry"
    );
    for root in &exchange.roots {
        exchange.runtime.block_on(root.restart_all())?;
    }
    let recovered = exchange.observe(&transaction, &approvals, AmxOutcomeV1::Abort, [true; 2])?;
    ensure!(
        recovered == resumed,
        "restart must preserve the certified Abort, refund and late bank delivery"
    );
    // The bank receipts bind the Global decision, but the Global carrier
    // also has its own authorization witnesses, execution output and fee.
    let replay = exchange.global_progress(&transaction, GlobalProgress::Expiry)?;
    let original = proofs::evidence(expiry.block(), 0)?;
    let restored = proofs::evidence(replay.block(), 0)?;
    let (External(signed), External(replayed)) = (&original.entrypoint, &restored.entrypoint)
    else {
        return Err(eyre!("expiry must be a signed Global network input"));
    };
    ensure!(
        replay.height() == expiry.height()
            && restored.block_hash == original.block_hash
            && signed.encode_wire_v1()? == replayed.encode_wire_v1()?
            && restored.output_hash == original.output_hash
            && restored.output.result().nexus_fee_receipt()
                == original.output.result().nexus_fee_receipt(),
        "restart must preserve the exact funded Global expiry and its execution receipt"
    );
    exchange.audit_fees(after)?;
    exchange.assert_no_background_blocks(after)
}
