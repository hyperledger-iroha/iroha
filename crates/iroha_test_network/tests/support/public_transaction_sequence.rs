//! Public transaction and signed-snapshot assertions shared by real-custody fixtures.
//! Process, routing and credential ownership stay with the calling fixture.

use color_eyre::eyre::{Result, WrapErr as _, ensure, eyre};
use futures::future::try_join_all;
use iroha::client::{AccountTransactionDraft, Client, FeeQuoteRequest};
use iroha_data_model::{
    Level,
    isi::{InstructionBox, Log, SetKeyValue},
    transaction::FeePaymentIntent,
};
use iroha_model_base::metadata::Metadata;
use iroha_test_network::read_on_dedicated_thread;
use norito::json::{self, Value};
use std::{
    fs,
    io::{BufRead as _, BufReader},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::{Instant, sleep, timeout_at};

/// Submit one exact signed public transaction, then prove its common committed
/// carrier through every validator's own state as well as global routed state.
/// The caller restarts its real-custody validator between sequence two and three.
pub(super) async fn submit_and_observe(
    client: &Client,
    observers: &[Client],
    sequence: u8,
    preceding_applied_height: u64,
) -> Result<u64> {
    ensure!(
        (1..=3).contains(&sequence),
        "public transaction sequence must be one through three"
    );
    submit_instruction_and_observe(
        client,
        observers,
        Log::new(
            Level::INFO,
            format!("strict Taira public transaction {sequence}"),
        )
        .into(),
        preceding_applied_height,
    )
    .await
}

/// Exercise ordinary publication on the entire signed prefix before the
/// first pulse. Reuse one metadata entry, keeping account growth bounded.
pub(super) async fn advance_to_pulse_parent(observers: &[Client], installed: u64) -> Result<()> {
    use super::epoch_retention::{CADENCE_MS, PULSE_PARENT};
    ensure!(
        installed == 5 && installed < PULSE_PARENT,
        "unexpected installed height"
    );
    let client = observers
        .first()
        .ok_or_else(|| eyre!("missing fixture writer"))?;
    let authority = client.to_builder().account;
    let key = "beacon_prefix_height".parse::<iroha_model_base::name::Name>()?;
    for height in installed + 1..=PULSE_PARENT {
        let update = SetKeyValue::account(authority.clone(), key.clone(), norito::json!(height));
        let applied =
            submit_instruction_and_observe(client, observers, update.into(), height - 1).await?;
        ensure!(
            applied == height,
            "paid epoch prefix skipped the expected height {height}"
        );
    }
    // The pending observation must extend past the earliest legal proposal
    // time. An unelapsed cadence cannot stand in for a missing provider.
    sleep(Duration::from_millis(CADENCE_MS)).await;
    Ok(())
}

async fn submit_instruction_and_observe(
    client: &Client,
    observers: &[Client],
    instruction: InstructionBox,
    preceding_applied_height: u64,
) -> Result<u64> {
    ensure!(
        observers.len() == 4,
        "public transaction observation requires four validators"
    );
    ensure!(
        preceding_applied_height >= 1,
        "preceding height must include applied genesis"
    );
    let mut builder = client.to_builder();
    builder.transaction_status_timeout = crate::FUNCTIONAL_FINALITY_TIMEOUT;
    builder.torii_request_timeout = iroha::config::DEFAULT_TORII_REQUEST_TIMEOUT;
    let client = builder.build()?;
    let account = client.account_client()?;
    let mut payload = account.prepare_transaction(AccountTransactionDraft::new(
        vec![instruction],
        FeePaymentIntent::authority(Vec::new(), None),
        Metadata::default(),
    ))?;
    let quote = account
        .quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload })
        .await?;
    ensure!(
        payload
            .fee_payment
            .has_same_payer_and_gas_bound(&quote.intent),
        "fee quote changed the selected payer or gas bound"
    );
    payload.fee_payment = quote.intent;
    let transaction = account.sign_transaction(payload)?;
    let expected_hash = transaction.hash();
    let submitted_hash = account
        .submit_transaction_and_wait(&transaction)
        .await
        .wrap_err("the exact public transaction did not reach state-resolved Applied")?;
    ensure!(
        submitted_hash == expected_hash,
        "submission returned a different signed transaction hash"
    );
    let expected_hex: String = expected_hash
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    // As before extraction, all-peer observation begins after SDK reconciliation.
    // It cannot cancel a potentially durable admission or cause resubmission.
    let deadline = Instant::now() + Duration::from_secs(90);
    let applied_height = timeout_at(deadline, async {
        loop {
            let observations = try_join_all(observers.iter().map(|observer| async move {
                let observation_client = observer.clone();
                let bounded_client = move || -> Result<Client> {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    ensure!(!remaining.is_zero(), "four-peer public transaction observation exceeded its fixed 90-second deadline");
                    let mut builder = observation_client.to_builder();
                    builder.torii_request_timeout = iroha::config::DEFAULT_TORII_REQUEST_TIMEOUT.min(remaining);
                    Ok(builder.build()?)
                };
                let global = bounded_client()?.fetch_transaction_status_response_global(expected_hash).await?;
                // Global fanout alone cannot demonstrate this validator's state.
                let status = crate::validator_status_until(&bounded_client()?, deadline).await?;
                let local = read_on_dedicated_thread(move || {
                    // Recompute after scheduling, immediately before blocking I/O.
                    bounded_client()?.get_transaction_status_response_local(expected_hash)
                }).await?;
                Ok::<_, color_eyre::Report>((status.blocks, global, local))
            })).await?;
            let all_applied = observations.iter().all(|(height, global, local)| {
                [("global", global), ("local", local)].iter().all(|(scope, response)| {
                    response.as_ref().is_some_and(|response| {
                        response.hash == expected_hex
                            && response.scope == *scope
                            && response.resolved_from == "state"
                            && response.status.kind == "Applied"
                            && response.status.block_height.is_some_and(|applied| applied > 1 && *height >= applied)
                    })
                })
            });
            if all_applied {
                let applied_height = observations[0].1.as_ref().unwrap().status.block_height;
                ensure!(observations.iter().all(|(_, global, local)| {
                    global.as_ref().unwrap().status.block_height == applied_height
                        && local.as_ref().unwrap().status.block_height == applied_height
                }), "peers disagree on the exact transaction's applied height");
                eprintln!("Taira four-peer public transaction Applied in local and global state: hash={expected_hex}, height={applied_height:?}, peer_heights={:?}", observations.iter().map(|(height, _, _)| *height).collect::<Vec<_>>());
                return Ok::<_, color_eyre::Report>(applied_height.expect("all observations have an Applied height"));
            }
            eprintln!("waiting for all four peers to apply exact public transaction {expected_hex}: {observations:?}");
            sleep(Duration::from_millis(200)).await;
        }
    }).await.map_err(|_| eyre!("four-peer public transaction observation exceeded its fixed 90-second deadline"))??;
    ensure!(
        applied_height > preceding_applied_height,
        "each sequential transaction must reach a later committed height"
    );
    Ok(applied_height)
}

/// Inspect the exact snapshot directory containing `current` and `generations`.
/// Check publication and the fixture's commitment profile. The daemon selects
/// authenticated generations below the durable tip during restart.
pub(super) fn snapshot_height(root: &Path) -> Result<Option<u64>> {
    let pointer = match fs::read_to_string(root.join("current")) {
        Ok(pointer) => pointer,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let digest = pointer.trim();
    ensure!(
        digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "snapshot generation pointer is malformed"
    );
    let generation = root.join("generations").join(digest);
    for artifact in [
        "snapshot.data",
        "snapshot.sha256",
        "snapshot.sig",
        "snapshot.fast.norito",
        "snapshot.merkle.json",
    ] {
        let metadata = fs::metadata(generation.join(artifact))?;
        ensure!(
            metadata.is_file() && metadata.len() > 0,
            "published snapshot is missing its complete signed artifact set"
        );
    }
    let snapshot: Value = json::from_slice(&fs::read(generation.join("snapshot.data"))?)?;
    let profile = snapshot
        .get("world")
        .and_then(|world| world.get("runtime_selection"))
        .and_then(|selection| selection.get("blocks"))
        .and_then(|blocks| blocks.get("commitment_profile"))
        .ok_or_else(|| eyre!("snapshot has no block commitment profile"))?;
    let profile: iroha_data_model::runtime::definition::DefinitionId =
        json::from_value(profile.clone())?;
    ensure!(
        profile
            == iroha_core::runtime::release_catalog()?
                .baseline
                .commitment_profile,
        "real-custody fixture requires the baseline World commitment profile"
    );
    let hashes = snapshot
        .get("block_hashes")
        .and_then(Value::as_array)
        .ok_or_else(|| eyre!("published snapshot has no committed block-hash vector"))?;
    Ok(Some(u64::try_from(hashes.len())?))
}

/// Require the native JSON event to identify the exact published height.
pub(super) fn published_snapshot(logs: &[PathBuf], height: u64) -> Result<bool> {
    const MESSAGE: &str = "Successfully created a snapshot of state";
    for path in logs {
        for line in BufReader::new(fs::File::open(path)?).lines() {
            let line = line?;
            if !line.contains(MESSAGE) {
                continue;
            }
            let Ok(record) = json::from_str::<Value>(&line) else {
                continue;
            };
            if record.get("target").and_then(Value::as_str) == Some("iroha_core::snapshot")
                && record.get("fields").is_some_and(|fields| {
                    fields.get("message").and_then(Value::as_str) == Some(MESSAGE)
                        && fields.get("at_height").and_then(Value::as_u64) == Some(height)
                })
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// A signed World-only generation lacks complete State authority even after
/// its successor is durable. Missing, corrupt or tip-only bundles also cause
/// replay, so require the daemon's specific refusal.
pub(super) fn declined_world_only_snapshot(logs: &[PathBuf]) -> Result<bool> {
    const STARTUP: &str = "irohad::startup_preparation";
    let mut refused = false;
    for path in logs {
        for line in BufReader::new(fs::File::open(path)?).lines() {
            let line = line?;
            if !line.contains(STARTUP) {
                continue;
            }
            let Ok(record) = json::from_str::<Value>(&line) else {
                continue;
            };
            if record.get("target").and_then(Value::as_str) != Some(STARTUP) {
                continue;
            }
            let Some(fields) = record.get("fields") else {
                continue;
            };
            match fields.get("message").and_then(Value::as_str) {
                Some(
                    "Successfully loaded the state from a snapshot"
                    | "Didn't find a state snapshot; creating an empty state",
                ) => return Ok(false),
                Some(
                    "Failed to load state snapshot; checking whether Kura can rebuild from an empty state",
                ) => {
                    if fields.get("error").and_then(Value::as_str)
                        != Some("NativeExecutionReplayRequired")
                    {
                        return Ok(false);
                    }
                    refused = true;
                }
                _ => {}
            }
        }
    }
    Ok(refused)
}

#[test]
fn world_only_restart_requires_exact_daemon_decision_and_publication() -> Result<()> {
    let root = tempfile::tempdir()?;
    let logs = [root.path().join("stdout")];
    let refused = r#"{"fields":{"message":"Failed to load state snapshot; checking whether Kura can rebuild from an empty state","error":"NativeExecutionReplayRequired"},"target":"irohad::startup_preparation"}"#;
    let published = r#"{"fields":{"message":"Successfully created a snapshot of state","at_height":186},"target":"iroha_core::snapshot"}"#;
    for wrong in [
        refused.replace("::startup_preparation", "::other"),
        refused.replace(
            "NativeExecutionReplayRequired",
            "SuccessorRequired { snapshot_height: 186 }",
        ),
        refused.replace("NativeExecutionReplayRequired", "Serialization"),
        refused.replace("error", "err"),
        refused.replace("Kura", "other"),
        published.to_owned(),
    ] {
        fs::write(&logs[0], wrong)?;
        assert!(!declined_world_only_snapshot(&logs)?);
    }
    fs::write(&logs[0], refused)?;
    assert!(declined_world_only_snapshot(&logs)?);
    fs::write(&logs[0], published)?;
    assert!(published_snapshot(&logs, 186)?);
    assert!(!published_snapshot(&logs, 187)?);
    fs::write(&logs[0], published.replace("::snapshot", "::other"))?;
    assert!(!published_snapshot(&logs, 186)?);
    Ok(())
}

#[test]
fn snapshot_height_requires_a_complete_baseline_generation() -> Result<()> {
    let root = tempfile::tempdir()?;
    assert_eq!(snapshot_height(root.path())?, None);
    let digest = "a".repeat(64);
    let generation = root.path().join("generations").join(&digest);
    fs::create_dir_all(&generation)?;
    fs::write(root.path().join("current"), digest)?;
    for sidecar in [
        "snapshot.sha256",
        "snapshot.sig",
        "snapshot.fast.norito",
        "snapshot.merkle.json",
    ] {
        fs::write(generation.join(sidecar), "fixture")?;
    }
    let data = generation.join("snapshot.data");
    let baseline = iroha_core::runtime::release_catalog()?
        .baseline
        .commitment_profile;
    let mut foreign = baseline;
    foreign.0[0] ^= 1;
    for profile in [foreign, baseline] {
        let snapshot = norito::json!({
            "world": {"runtime_selection": {"blocks": {"commitment_profile": profile}}},
            "block_hashes": ["first", "second"]
        });
        fs::write(&data, json::to_vec(&snapshot)?)?;
        if profile == baseline {
            assert_eq!(snapshot_height(root.path())?, Some(2));
        } else {
            assert!(snapshot_height(root.path()).is_err());
        }
    }
    fs::write(generation.join("snapshot.sig"), [])?;
    assert!(snapshot_height(root.path()).is_err());
    Ok(())
}
