//! Verify a real one-shot scheduled trigger across stable post-activation cuts.
use super::*;
use iroha_data_model::{
    block::{
        consensus::SumeragiRootScope, decode_framed_signed_block,
        execution_output::ExecutionOutputV1,
    },
    sumeragi_finality::{FinalityValidator, SumeragiFinalityProof, SumeragiFinalityVerifier},
    trigger::action::TimeTriggerRetryPolicy,
};
use iroha_version::codec::EncodeVersioned;
use std::{num::NonZeroU32, time::Instant};

fn proof(reader: &Client, height: u64) -> Result<SumeragiFinalityProof> {
    reader.client().get_sumeragi_finality_proof(
        NonZeroU64::new(height).ok_or_else(|| eyre!("zero proof height"))?,
        SumeragiRootScope::Global,
    )
}

/// Stream the certified prefix so a Taira-cadence run keeps only the bounded restart state.
fn trusted_checkpoint(fixture: &Fixture, reader: &Client, height: u64) -> Result<Vec<u8>> {
    let provisioned = fixture.network.native_genesis_provisioning_bundle()?;
    let manifest = json::from_slice(&provisioned.manifest_json)?;
    let genesis = iroha_genesis::validate_prepared_genesis_bundle(
        &provisioned.signed_wire,
        &manifest,
        &provisioned.public_key,
        provisioned.block_hash,
    )?;
    ensure!(
        NetworkId::from_genesis_hash(genesis.expected_hash()) == fixture.network.network_id()
            && genesis.validator_pops().len() == 4,
        "witness fixture genesis differs"
    );
    let validators = genesis
        .validator_pops()
        .iter()
        .map(|(key, pop)| FinalityValidator {
            public_key: key.clone(),
            proof_of_possession: pop.clone(),
        })
        .collect();
    let mut verifier = SumeragiFinalityVerifier::new(
        genesis.block(),
        fixture.network.chain_id().as_ref(),
        validators,
    )?;
    for h in 1..height {
        verifier.verify(&proof(reader, h)?)?;
        verifier.retain_recent_decisions(3);
    }
    let tip = proof(reader, height)?;
    verifier.verify(&tip)?;
    Ok(verifier.export_checkpoint(&tip)?.encode_canonical()?)
}

fn evidence_json(fixture: &Fixture, path: &str) -> Result<Vec<u8>> {
    let peer = &fixture.network.peers()[3];
    fixture.runtime.block_on(async {
        let mut response = reqwest::Client::new()
            .get(format!("{}{path}", peer.torii_url().trim_end_matches('/')))
            .timeout(Duration::from_secs(60))
            .send()
            .await?
            .error_for_status()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                bytes.len().saturating_add(chunk.len()) <= 32 * 1024 * 1024,
                "oversized witness evidence"
            );
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    })
}

pub(super) fn verify(fixture: &Fixture, label: &str) -> Result<()> {
    let python = std::env::var_os("IROHA_LIFECYCLE_TEST_PYTHON").ok_or_else(|| {
        eyre!("set IROHA_LIFECYCLE_TEST_PYTHON to the interpreter with the matching native SDK")
    })?;
    let expected_spartan = match label {
        "parliament" => false,
        "spartan" => true,
        _ => return Err(eyre!("unknown witness stage {label}")),
    };
    let network = &fixture.network;
    let client = network.client();
    let reader = network.peers()[3].client();
    let selection = super::super::selection(&network.peers()[0])?;
    let owners = iroha_data_model::runtime::lifecycle_binding_owners(&selection)
        .ok_or_else(|| eyre!("unrecognized witness binding groups"))?;
    ensure!(
        owners.parliament.is_some() && owners.spartan.is_some() == expected_spartan,
        "incorrect witness stage selection"
    );
    let before = tip(&client)?;
    let start = Duration::from_millis(unix_ms()?) + Duration::from_secs(4);
    let trigger_id: TriggerId = format!("parliament_witness_{label}").parse()?;
    let action = iroha_data_model::trigger::action::Action::new(
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "lifecycle witness".to_owned(),
        ))],
        Repeats::Exactly(1),
        client.client().account().clone(),
        TimeEventFilter::new(ExecutionTime::Schedule(
            TimeSchedule::starting_at(start).with_period(Duration::from_secs(1)),
        )),
    )?
    .with_retry_policy(TimeTriggerRetryPolicy {
        max_retries: NonZeroU32::new(1).unwrap(),
        retry_after_ms: NonZeroU64::new(1_000).unwrap(),
    })?;
    let original = TransactionBuilder::new(
        network.network_id(),
        client.client().account().clone(),
        fee(),
    )
    .with_instructions([Register::trigger(Trigger::new(trigger_id.clone(), action))])
    .sign(client.client().key_pair().private_key());
    client.submit_transaction_and_wait(&original)?;
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut scanned = before;
    let mut registration = None;
    let mut fired = false;
    let end = loop {
        let tip_height = tip(&client)?;
        ensure!(
            tip_height.saturating_sub(before) <= 128,
            "unexpected witness traffic; preserve a bounded window"
        );
        for height in scanned + 1..=tip_height {
            let block = decode_framed_signed_block(&proof(&client, height)?.block_wire)?;
            if block
                .network_entrypoints()
                .any(|tx| tx.hash() == original.hash_as_entrypoint())
            {
                registration = Some(height);
            }
            for row in block.execution_outputs() {
                if let ExecutionOutputV1::TimeWithLifecycle(output) = row
                    && output.execution.invocation.trigger.trigger_id == trigger_id
                {
                    ensure!(!fired, "scheduled trigger ran twice");
                    fired = true;
                }
            }
        }
        if fired && registration.is_some_and(|h| tip_height > h) {
            break tip_height;
        }
        ensure!(
            Instant::now() < deadline,
            "timed out waiting for the scheduled callback and its next certified cut"
        );
        scanned = tip_height;
        tick(&client)?;
    };
    let registration = registration.ok_or_else(|| eyre!("missing registration"))?;
    bootstrap::governed::await_height_on_every_peer(network, end)?;
    let path = network
        .env_dir()
        .join(format!("parliament-witness-{label}"));
    fs::create_dir(&path)?;
    let previous = registration
        .checked_sub(1)
        .ok_or_else(|| eyre!("no predecessor"))?;
    fs::write(
        path.join("checkpoint.nrt"),
        trusted_checkpoint(fixture, &reader, previous)?,
    )?;
    fs::write(path.join("registration.wire"), original.encode_versioned())?;
    let proofs = (previous..=end)
        .map(|h| proof(&reader, h))
        .collect::<Result<Vec<_>>>()?;
    fs::write(path.join("proofs.json"), json::to_vec(&proofs)?)?;
    fs::write(
        path.join("witness.json"),
        evidence_json(
            fixture,
            &format!("/v1/triggers/lifecycle-witness?start_height={registration}&end_height={end}"),
        )?,
    )?;
    fs::write(
        path.join("activation.json"),
        evidence_json(fixture, "/v1/triggers/lifecycle-activation")?,
    )?;
    let program = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/taira_keyed_state_campaign/parliament/verify_witness.py");
    fs::write(
        path.join("expected.json"),
        json::to_vec(&norito::json!({
            "network": (network.network_id().to_string()),
            "chain": (network.chain_id().to_string()),
            "discriminant": (network.native_genesis_provisioning_bundle()?.chain_discriminant),
            "trigger": (trigger_id.to_string()),
            "selection": (selection.id()?),
            "registration": registration,
            "end": end
        }))?,
    )?;
    let mut command = iroha_fs::ProcessCommand::new(python)?;
    command.arg(program).arg(&path);
    let output = output_with_timeout(command, process_timeout())?;
    fs::write(path.join("python.stdout"), &output.stdout)?;
    fs::write(path.join("python.stderr"), &output.stderr)?;
    ensure!(
        output.status.success(),
        "Python witness verification: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    println!(
        "{} cuts={registration}..{end}",
        String::from_utf8_lossy(&output.stdout).trim()
    );
    Ok(())
}

#[test]
#[ignore = "four real local peers, the campaign daemon and matching installed native Python SDK"]
fn both_activated_selections_certify_a_registered_scheduled_trigger() -> Result<()> {
    let fixture = super::predecessor()?;
    let parliament = bootstrap::activate(&fixture)?;
    verify(&fixture, "parliament")?;
    let spartan = decision::enact(&fixture, &parliament)?;
    settlement::activate(&fixture, &spartan)?;
    verify(&fixture, "spartan")
}
