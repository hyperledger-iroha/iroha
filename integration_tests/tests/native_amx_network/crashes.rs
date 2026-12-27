//! Interrupt a real Global relay at each publication of Bank A's first Prepare.
//! Each case has fresh roots, so an earlier delivery cannot satisfy a later cut.

use std::{borrow::Cow, fs::File, os::unix::fs::MetadataExt as _, path::Path, time::Duration};

use iroha::workflow::{
    AttemptEvidenceKindV1, TransactionOperationV1, TransactionStateV1 as State, WorkflowJournalV1,
    WorkflowKindV1, contract::MAX_WORKFLOW_JOURNAL_BYTES_V1,
};
use iroha_crypto::Hash;
use iroha_data_model::transaction::{SignedTransaction, TransactionBuilder, TransactionPayload};
use iroha_test_network::PeerLifecycleEvent;
use iroha_version::codec::DecodeVersioned as _;

use super::*;

// The expected state is what must survive on disk, including the two cuts
// immediately before the next write. Keep it independent of the probe selector.
macro_rules! crash_case {
    ($name:ident, $index:literal, $state:ident) => {
        #[test]
        #[ignore = "12 disposable validators and TEST_NETWORK_BIN_IROHAD_AMX_CRASH; use three permits and --test-threads=1"]
        fn $name() -> Result<()> {
            let daemon = std::env::var_os("TEST_NETWORK_BIN_IROHAD_AMX_CRASH")
                .ok_or_else(|| eyre!("missing disposable AMX probe binary"))?;
            let daemon = Path::new(&daemon).canonicalize()?;
            let exchange = Exchange::start(InitialRelays::Banks)?;
            recover(&exchange, &daemon, $index, State::$state)
        }
    };
}
crash_case!(after_plan, 0, Planned);
crash_case!(after_attempt_opened, 1, Prepared);
crash_case!(after_build_started, 2, Proving);
crash_case!(after_unsigned_payload, 3, ReadyToSign);
crash_case!(after_signature, 4, Signed);
crash_case!(after_dispatch_intent, 5, Submitting);
crash_case!(before_transport_acknowledgement, 6, Submitting);
crash_case!(after_transport_acknowledgement, 7, Pending);
crash_case!(before_finalized_publication, 8, Pending);
crash_case!(after_finalized_publication, 9, Finalized);

fn receipt_id(bytes: &[u8]) -> Result<&str> {
    ensure!(
        bytes.len() == 64
            && bytes
                .iter()
                .all(|v| v.is_ascii_digit() || matches!(v, b'a'..=b'f')),
        "invalid disposable workflow receipt"
    );
    Ok(std::str::from_utf8(bytes)?)
}

#[test]
fn receipt_identifies_one_lowercase_digest_without_path_components() {
    let valid = "12abcdef".repeat(8);
    assert_eq!(receipt_id(valid.as_bytes()).unwrap(), valid);
    for invalid in [
        valid.to_uppercase(),
        format!("{valid}\n"),
        "../a".repeat(16),
        valid[..63].to_owned(),
    ] {
        assert!(receipt_id(invalid.as_bytes()).is_err());
    }
}

fn operation(dir: &Path, id: &str, destination: &str) -> Result<TransactionOperationV1> {
    let bytes =
        iroha_fs::read_private(dir.join(id).join("journal"), MAX_WORKFLOW_JOURNAL_BYTES_V1)?;
    let journal = WorkflowJournalV1::decode_record(&bytes)?;
    ensure!(
        journal.id().to_hex() == id
            && journal.identity.network == destination
            && journal.identity.kind == WorkflowKindV1::AmxRelay
            && journal.steps.len() == 1,
        "receipt must select the original destination and journal"
    );
    journal
        .steps
        .into_iter()
        .next()
        .and_then(|step| step.transaction)
        .ok_or_else(|| eyre!("expected one AMX transaction step"))
}

// Before publishing its receipt, the probe verifies this slot with the
// daemon's own signed-record decoder. Keep the file open across restart.
fn stopped_checkpoint(dir: &iroha_fs::PrivateDirectory) -> Result<File> {
    let names =
        dir.entries(iroha_config::parameters::defaults::amx_relay::MAX_PENDING_FINALITY_WALKS + 6)?;
    let mut pending = names.iter().filter(|name| {
        name.to_str()
            .is_some_and(|s| s.ends_with(".pending-finality"))
    });
    let name = pending
        .next()
        .ok_or_else(|| eyre!("missing original Bank A custody"))?;
    ensure!(
        pending.next().is_none(),
        "expected only the first Prepare for Bank A"
    );
    Ok(dir.open_read(name)?)
}

// For cuts after transport, authenticate the original Prepare while no Global
// relay can send it again. In particular an interrupted acknowledgement and
// an interrupted dispatch intent both leave the journal in Submitting.
#[inline(never)]
fn sent_prepare(
    exchange: &Exchange,
    tx: [u8; 32],
    deadline: tokio::time::Instant,
) -> Result<CarrierReceipt> {
    let bank = &exchange.roots[1];
    let mut observer = Box::new(Observer::new(bank, &exchange.roots[0])?);
    exchange.runtime.block_on(async {
        tokio::time::timeout_at(deadline, async {
            loop {
                observer.refresh(bank, tx, deadline).await?;
                if let Some(prepared) = observer.preparation {
                    return Ok(prepared);
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        })
        .await
        .map_err(|_| eyre!("Bank A did not certify the interrupted dispatch before restart"))?
    })
}

// Finalized publication precedes custody retirement. The relay may immediately
// revisit the same source and reserve the same name. Keep the old inode alive
// through the check so a new file cannot be mistaken for the original one.
fn wait_closed(
    dir: &Path,
    id: &str,
    destination: &str,
    original: Option<&File>,
    deadline: std::time::Instant,
    mut now: impl FnMut() -> std::time::Instant,
) -> Result<TransactionOperationV1> {
    loop {
        ensure!(
            now() < deadline,
            "original Prepare journal or native checkpoint did not close"
        );
        let after = operation(dir, id, destination)?;
        let retired = match original {
            Some(file) => file.metadata()?.nlink() == 0,
            None => true,
        };
        // Reading and decoding the journal and checking the old inode are
        // part of the fee-drain budget, even on the last successful poll.
        let observed = now();
        ensure!(
            observed < deadline,
            "original Prepare journal or native checkpoint observation missed the deadline"
        );
        if after.state == State::Finalized && retired {
            return Ok(after);
        }
        std::thread::sleep(Duration::from_millis(200).min(deadline - observed));
    }
}

#[inline(never)]
fn recover(exchange: &Exchange, daemon: &Path, index: u8, state: State) -> Result<()> {
    let global = &exchange.roots[0];
    let destination = exchange.roots[1].network.network_id();
    let dir = exchange.custody.join("workflow-0");
    let receipt = exchange.custody.join(format!("workflow-0.crash-{index}"));
    ensure!(!receipt.try_exists()?);
    // Commit Begin before launching the probe. The ordinary relay cannot
    // race this first delivery, and the probe has no role in signing Begin.
    let (transaction, approvals) =
        exchange.begin(VOTED_DECISION_EXPIRY_SECS, 0xB0 + index, false)?;
    let peer = &global.network.validators()[0];
    let deadline = exchange.runtime.block_on(async {
        peer.shutdown().await;
        let mut events = peer.events();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        let mut last_event = None;
        let exit = tokio::time::timeout_at(deadline, async {
            peer.restart_with_amx_crash_daemon(
                global
                    .network
                    .config_layers_for_peer(peer)
                    .chain([Cow::Borrowed(&global.relay_layer)]),
                daemon,
                &dir,
                destination,
                index,
            )
            .await?;
            loop {
                let event = events.recv().await?;
                last_event = Some(event);
                match event {
                    PeerLifecycleEvent::Terminated { status } => {
                        ensure!(
                            status.code() == Some(71),
                            "probe missed publication {index}: {status}"
                        );
                        return Ok::<_, eyre::Report>(deadline);
                    }
                    PeerLifecycleEvent::Killed => return Err(eyre!("probe did not exit itself")),
                    _ => {}
                }
            }
        })
        .await;
        exit.map_err(|error| {
            eyre!(
                "probe {index} did not report exit 71 by the publication deadline (last event {last_event:?}): {error}"
            )
        })?
    })?;

    let bytes = iroha_fs::read_private(receipt, 64)?;
    let id = receipt_id(&bytes)?;
    let before = operation(&dir, id, &destination.to_string())?;
    ensure!(
        before.state == state && before.attempts.len() == usize::from(state != State::Planned),
        "wrong durable AMX state after publication {index}"
    );
    let saved = if index >= 8 {
        let pending = iroha_fs::PrivateDirectory::open(
            exchange
                .custody
                .join("workflow-0.finality")
                .join(hex::encode(destination.as_bytes())),
        )?;
        Some(stopped_checkpoint(&pending)?)
    } else {
        None
    };
    let sent = if index >= 6 {
        Some(sent_prepare(exchange, transaction.id()?, deadline)?)
    } else {
        None
    };
    ensure!(
        tokio::time::Instant::now() < deadline,
        "publication evidence deadline exhausted"
    );
    exchange.runtime.block_on(global.restart_service())?;
    let settled = exchange.observe(&transaction, &approvals, AmxOutcomeV1::Commit, [true; 2])?;
    // Include journal closure in the existing fee-drain budget.
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    let heights = exchange.quiescent_fee_heights()?;
    let prepared = settled.preparations[0].ok_or_else(|| eyre!("missing funded Prepare"))?;
    let after = wait_closed(
        &dir,
        id,
        &destination.to_string(),
        saved.as_ref(),
        deadline,
        std::time::Instant::now,
    )?;
    check_original(&before, &after, prepared)?;
    if let Some(sent) = sent {
        ensure!(
            sent == prepared
                && before.attempts[0].dispatch_ordinal == after.attempts[0].dispatch_ordinal,
            "a Prepare certified before restart must be recovered without another dispatch"
        );
    } else if index == 5 {
        ensure!(
            after.attempts[0].dispatch_ordinal > before.attempts[0].dispatch_ordinal,
            "interrupted dispatch intent must still need transport after restart"
        );
    }
    exchange.assert_no_background_blocks(heights)
}

fn check_original(
    before: &TransactionOperationV1,
    after: &TransactionOperationV1,
    prepared: CarrierReceipt,
) -> Result<()> {
    let [attempt] = after.attempts.as_slice() else {
        return Err(eyre!("recovery opened a replacement Prepare"));
    };
    ensure!(
        after.state == State::Finalized
            && attempt
                .evidence
                .as_ref()
                .is_some_and(|ev| ev.kind == AttemptEvidenceKindV1::Applied
                    && ev.block_height == Some(prepared.height)),
        "the journal must close on the certified Prepare"
    );
    let identity = attempt
        .identity
        .ok_or_else(|| eyre!("missing recovered identity"))?;
    ensure!(identity.signed_transaction_hash == *Hash::from(prepared.hash).as_ref());
    if let Some(original) = before.current_identity() {
        ensure!(original == identity, "restart changed the signed identity");
    }
    if let Some(bytes) = &before.signed_transaction {
        let signed = SignedTransaction::decode_all_versioned(bytes)?;
        signed.verify_signature()?;
        ensure!(signed.hash() == prepared.hash && Hash::new(bytes) == prepared.wire);
        ensure!(identity.entrypoint_hash == *Hash::from(signed.hash_as_entrypoint()).as_ref());
    }
    if let Some(bytes) = &before.unsigned_payload {
        let payload: TransactionPayload = norito::decode_canonical(bytes)?;
        let entrypoint =
            Hash::from(TransactionBuilder::from_payload(payload)?.hash_as_entrypoint());
        ensure!(identity.entrypoint_hash == *entrypoint.as_ref());
    }
    Ok(())
}

#[test]
fn finalized_journal_must_retire_original_even_if_the_name_is_reused() -> Result<()> {
    use iroha::workflow::{
        DriverIdentityV1, StepDescriptorV1, TransactionIdentityV1, TransactionInputV1 as Input,
        WorkflowBindingV1, WorkflowPlanV1,
    };
    let mut journal = WorkflowJournalV1::new(
        &WorkflowPlanV1 {
            kind: WorkflowKindV1::AmxRelay,
            instance: "prepare".into(),
            driver: DriverIdentityV1 {
                id: "native_amx_relay".into(),
                schema_version: 1,
            },
            request_context_digest: [4; 32],
            steps: vec![StepDescriptorV1::transaction("relay", [4; 32])],
        },
        &WorkflowBindingV1 {
            network: "bank".into(),
            authority: "relay".into(),
        },
        1,
    )?;
    journal.sequence = 1;
    for input in [
        Input::OpenAttempt,
        Input::BuildStarted,
        Input::PayloadBuilt { payload: vec![1] },
        Input::Signed {
            signed_transaction: vec![2],
            identity: TransactionIdentityV1 {
                signed_transaction_hash: [3; 32],
                entrypoint_hash: [3; 32],
            },
        },
        Input::DispatchIntent {
            retransmission_after_exact_absence: false,
        },
        Input::DispatchAccepted,
        Input::ReconciledApplied {
            block_height: Some(3),
        },
    ] {
        journal.apply_transaction(0, input)?;
    }
    let root = tempfile::tempdir()?;
    let id = journal.id().to_hex();
    let dir = iroha_fs::PrivateDirectory::open_or_create(root.path().join(&id))?;
    dir.write_atomic(
        "journal",
        &journal.encode_record()?,
        iroha_fs::PublishMode::CreateNew,
    )?;
    let name = "carrier.pending-finality";
    dir.write_atomic(name, b"checkpoint", iroha_fs::PublishMode::CreateNew)?;
    let original = stopped_checkpoint(&dir)?;
    dir.write_atomic(
        "another.pending-finality",
        b"other",
        iroha_fs::PublishMode::CreateNew,
    )?;
    assert!(stopped_checkpoint(&dir).is_err());
    dir.remove_private("another.pending-finality")?;
    let wait = |budget| {
        wait_closed(
            root.path(),
            &id,
            "bank",
            Some(&original),
            std::time::Instant::now() + budget,
            std::time::Instant::now,
        )
    };
    assert!(wait(Duration::from_millis(10)).is_err());
    dir.remove_private(name)?;
    dir.write_atomic(name, b"reopened", iroha_fs::PublishMode::CreateNew)?;
    // A correct finalized journal and retired inode cannot turn a late
    // observation into success. Advance exactly to the limit during the read.
    let start = std::time::Instant::now();
    let deadline = start + Duration::from_secs(2);
    let mut first = Some(start);
    let late = wait_closed(root.path(), &id, "bank", Some(&original), deadline, || {
        first.take().unwrap_or(deadline)
    });
    assert!(late.is_err_and(|error| {
        error
            .to_string()
            .contains("observation missed the deadline")
    }));
    assert_eq!(wait(Duration::from_secs(2))?.state, State::Finalized);
    Ok(())
}

#[test]
fn certified_prepare_must_close_one_original_attempt_at_its_actual_height() {
    use iroha::workflow::{AttemptEvidenceV1, TransactionAttemptV1, TransactionIdentityV1};

    let hash = Hash::new(b"original");
    let receipt = CarrierReceipt {
        hash: iroha_crypto::HashOf::from_untyped_unchecked(hash),
        height: 3,
        wire: Hash::new(b"wire"),
    };
    let attempt = TransactionAttemptV1 {
        ordinal: 1,
        identity: Some(TransactionIdentityV1 {
            signed_transaction_hash: *hash.as_ref(),
            entrypoint_hash: *hash.as_ref(),
        }),
        dispatch_ordinal: 1,
        possible_admissions: 1,
        evidence: Some(AttemptEvidenceV1 {
            kind: AttemptEvidenceKindV1::Applied,
            block_height: Some(3),
            detail: String::new(),
        }),
    };
    let saved = TransactionOperationV1 {
        state: State::Finalized,
        attempts: vec![attempt.clone()],
        unsigned_payload: None,
        signed_transaction: None,
    };
    check_original(&saved, &saved, receipt).unwrap();
    assert!(
        check_original(
            &saved,
            &saved,
            CarrierReceipt {
                height: 4,
                ..receipt
            }
        )
        .is_err()
    );
    let mut changed = saved.clone();
    changed.attempts[0]
        .identity
        .as_mut()
        .unwrap()
        .entrypoint_hash[0] ^= 1;
    assert!(check_original(&saved, &changed, receipt).is_err());
    let mut duplicate = saved.clone();
    duplicate.attempts.push(attempt);
    assert!(check_original(&saved, &duplicate, receipt).is_err());
}
