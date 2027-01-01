//! Shared real four-validator network builders and signed fee funding for the Parliament corridors.
//! All transitions are submitted as signed transactions; there is no direct certificate/state setup.
#[path = "sora_parliament_replay.rs"]
mod evidence;
use super::*;
pub(crate) use evidence::Sample;
use iroha::data_model::prelude::AssetId;

/// Positive corridor genesis: proof-valid beacon custody and the short signed `NPoS` epoch
/// whose native pre-boundary pulses are the only sortition slots.
pub fn builder(builder: NetworkBuilder) -> NetworkBuilder {
    with_signed_npos_epoch(
        builder_with_signer_modes(builder, POSITIVE_BEACON_SIGNER_MODES),
        CORRIDOR_NPOS_EPOCH_LENGTH_BLOCKS,
    )
}

/// The same citizen and governance genesis with caller-selected beacon custody and no
/// explicit `NPoS` snapshot, so the network signs the default epoch length.
pub fn builder_with_signer_modes(
    builder: NetworkBuilder,
    signer_modes: [ParliamentBeaconSignerMode; VALIDATOR_COUNT],
) -> NetworkBuilder {
    let citizens = citizen_accounts(&citizen_keys());
    let mut builder = builder
        .with_npos_consensus()
        .with_parliament_beacon_signer_modes(signer_modes)
        .with_block_cadence(EXACT_HEIGHT_SUBMISSION_CADENCE)
        .with_config_layer(|layer| {
            layer
                .write(
                    ["concurrency", "rayon_global_threads"],
                    PARLIAMENT_NETWORK_RAYON_THREADS_PER_PEER,
                )
                // Keep mandatory SoraNet admission enabled while bounding the
                // localhost-only puzzle cost so this corridor measures
                // Parliament/consensus liveness rather than Argon2 contention.
                .write(
                    [
                        "network",
                        "soranet_handshake",
                        "pow",
                        "puzzle",
                        "memory_kib",
                    ],
                    i64::from(iroha_crypto::soranet::puzzle::MIN_MEMORY_KIB),
                )
                .write(
                    ["network", "soranet_handshake", "pow", "puzzle", "time_cost"],
                    1_i64,
                )
                .write(
                    ["network", "soranet_handshake", "pow", "puzzle", "lanes"],
                    1_i64,
                )
                .write(["nexus", "lane_count"], 1_i64)
                .write(
                    ["nexus", "storage", "local_budget_bytes"],
                    TEST_NEXUS_LOCAL_STORAGE_BUDGET_BYTES,
                )
                .write(["gov", "citizenship_bond_amount"], "0")
                .write(
                    ["gov", "min_enactment_delay"],
                    i64::try_from(MIN_ENACTMENT_DELAY)
                        .expect("fixture phase length fits TOML integer"),
                )
                .write(["gov", "parliament_alternate_size"], 0_i64)
                .write(
                    ["gov", "parliament_invitation_phase_blocks"],
                    i64::try_from(INVITATION_PHASE_BLOCKS)
                        .expect("fixture phase length fits TOML integer"),
                )
                .write(["gov", "parliament_public_finding_phase_blocks"], 20_i64)
                .write(["gov", "rules_committee_size"], i64::from(BODY_SEATS))
                .write(["gov", "agenda_council_size"], i64::from(BODY_SEATS))
                .write(["gov", "interest_panel_size"], i64::from(BODY_SEATS))
                .write(["gov", "review_panel_size"], i64::from(BODY_SEATS))
                .write(["gov", "oversight_committee_size"], i64::from(BODY_SEATS))
                .write(["gov", "policy_jury_size"], i64::from(BODY_SEATS))
                .write(["gov", "confirmation_jury_size"], i64::from(BODY_SEATS));
        });
    for citizen in &citizens {
        builder = builder
            .with_genesis_instruction(Register::account(Account::new(citizen.clone())))
            .with_genesis_instruction(RegisterCitizen {
                owner: citizen.clone(),
                amount: 0_u64.into(),
            });
    }

    builder
}

// Caller-registered citizens are absent from the network's fee bootstrap. Fund them with
// ordinary signed transfers using the exact XOR definition in the signed NPoS parameters.
// Report the number of signed batches so an isolated corridor can track its exact tip.
pub async fn fund_citizen_fees(
    network: &iroha_test_network::Network,
    client: &Client,
    citizens: &[AccountId],
) -> Result<u64> {
    let mut snapshots = network
        .genesis_isi()
        .iter()
        .flatten()
        .filter_map(|instruction| instruction.as_any().downcast_ref::<SetParameter>())
        .filter_map(|set| match set.inner() {
            Parameter::Custom(custom) if custom.id() == &SumeragiNposParameters::parameter_id() => {
                Some(custom)
            }
            _ => None,
        });
    let parameters = snapshots
        .next()
        .map(SumeragiNposParameters::from_custom_parameter)
        .transpose()?
        .flatten()
        .ok_or_else(|| eyre!("citizen fee funding requires signed canonical NPoS parameters"))?;
    if snapshots.next().is_some() {
        return Err(eyre!(
            "citizen fee funding refuses duplicate NPoS snapshots"
        ));
    }
    let source = AssetId::of(
        parameters.xor_asset_definition_id,
        client.client().account().clone(),
    );
    // One transaction carries at most the transfers the committed FASTPQ source policy
    // admits per entry; a larger batch is rejected as a whole.
    let transfers_per_transaction = usize::try_from(
        iroha_data_model::parameter::fastpq_source::FastpqSourcePolicyV1::bootstrap()
            .intrinsic
            .max_transcripts,
    )?;
    let batches = citizens.chunks(transfers_per_transaction);
    let count = u64::try_from(batches.len())?;
    for batch in batches {
        submit_parliament_instructions(
            client,
            batch.iter().map(|citizen| {
                iroha_data_model::isi::Transfer::asset_quantity(
                    source.clone(),
                    10_000_u32,
                    citizen.clone(),
                )
            }),
        )
        .await?;
    }
    Ok(count)
}

/// Kura can persist the carrier before the peer publishes its State. Require
/// every peer to expose the exact expected height before inspecting the result.
pub async fn observe_economic_height(
    network: &iroha_test_network::Network,
    height: u64,
) -> Result<()> {
    network.ensure_blocks(height).await?;
    for peer in network.peers() {
        observe_exact_height(&peer.client(), height, "economic State publication").await?;
    }
    Ok(())
}

/// Keep independently replayable public evidence from this synthetic network
/// separate from the nodes' configuration, logs and signing material. Witnesses
/// may differ across validators. The certified context and World roots must agree.
pub(crate) async fn retain_economic_history(
    network: &iroha_test_network::Network,
    tip: u64,
    sample: Sample,
) -> Result<()> {
    use iroha_data_model::sumeragi_finality::{
        FinalityValidator, SumeragiFinalityProof, SumeragiFinalityVerifier,
    };
    use std::fs;

    let dir = network.env_dir().join("economic-evidence");
    fs::create_dir_all(&dir)?;
    let genesis = network.native_genesis_provisioning_bundle()?;
    fs::write(dir.join("manifest.json"), genesis.manifest_json)?;
    fs::write(dir.join("genesis.wire"), genesis.signed_wire)?;
    fs::write(dir.join("signer.pub"), genesis.public_key.to_string())?;
    fs::write(dir.join("genesis.hash"), genesis.block_hash.to_string())?;
    let manifest = norito::json::from_slice(&fs::read(dir.join("manifest.json"))?)?;
    let anchor = iroha_genesis::validate_prepared_genesis_bundle(
        &fs::read(dir.join("genesis.wire"))?,
        &manifest,
        &genesis.public_key,
        genesis.block_hash,
    )?;
    let mut context = None;
    for (index, peer) in network.peers().iter().enumerate() {
        let validators = anchor
            .validator_pops()
            .iter()
            .map(|(key, pop)| FinalityValidator {
                public_key: key.clone(),
                proof_of_possession: pop.clone(),
            })
            .collect();
        let mut replay =
            SumeragiFinalityVerifier::new(anchor.block(), network.chain_id().as_ref(), validators)?;
        let path = dir.join(format!("validator-{index}"));
        fs::create_dir(&path)?;
        let common = dir.clone();
        let mut previous = None;
        let (_, last) = finality::visit_certified_prefix(
            network,
            &peer.client(),
            tip,
            move |proof, certified| {
                let height = certified.height();
                // Re-read the actual retained bytes through an independent verifier.
                let saved = path.join(format!("{height:04}.nrt"));
                fs::write(&saved, norito::encode_canonical(proof)?)?;
                let proof: SumeragiFinalityProof = norito::decode_canonical(&fs::read(saved)?)?;
                let restored = replay.verify(&proof)?;
                assert_eq!(restored.context_id(), certified.context_id());
                let execution = restored.execution();
                assert_eq!(restored.header().prev_block_hash(), previous);
                previous = Some(restored.block().hash());
                let compare = |height: u64, kind: &str, id: String| -> Result<()> {
                    let file = common.join(format!("{height:04}.{kind}"));
                    if index == 0 {
                        fs::write(file, id)?;
                    } else {
                        assert_eq!(fs::read_to_string(file)?, id);
                    }
                    Ok(())
                };
                compare(height, "context", certified.context_id().to_string())?;
                compare(
                    height,
                    "executed",
                    hex::encode(execution.world_state_root.0),
                )?;
                // Publication includes changes after execution. Only the next
                // certified pre-state authenticates that published World.
                if height > 1 {
                    compare(
                        height - 1,
                        "published",
                        hex::encode(execution.parent_world_state_root.0),
                    )?;
                }
                Ok(())
            },
        )
        .await?;
        assert_eq!(last.height(), tip);
        let observed = last.context_id();
        assert_eq!(*context.get_or_insert(observed), observed);
    }
    assert_eq!(network.peers().len(), VALIDATOR_COUNT);
    // Run the offline reader with pins from this fixture, independent of
    // the retained files. Keep the handoff format executable in CI.
    evidence::verify(
        sample,
        &dir,
        &genesis.public_key.to_string(),
        &genesis.block_hash.to_string(),
        tip,
        &context
            .ok_or_else(|| eyre!("empty validator history"))?
            .to_string(),
    )?;
    // Network::drop removes a successful run. Move only the checked public
    // records to a private sibling. Do not retain validator working directories.
    let saved = tempfile::Builder::new().prefix("parliament-").tempdir_in(
        network
            .env_dir()
            .parent()
            .ok_or_else(|| eyre!("missing network parent"))?,
    )?;
    std::fs::rename(&dir, saved.path().join("economic-evidence"))?;
    let path = saved.keep().join("economic-evidence");
    eprintln!("Parliament economic proofs at {}", path.display());
    Ok(())
}

/// The default selection has no economic binding. Each validator must refuse
/// the signed envelope at admission, before any block can carry it (§5.2).
/// The funded exercise separately verifies a committed execution refusal.
pub async fn assert_economic_release_refused(
    network: &iroha_test_network::Network,
    operation: &iroha_data_model::governance::economics::OperationV1,
    prior: u64,
) -> Result<u64> {
    use iroha_data_model::{
        governance::economics::RefusalV1, isi::producer_finance::ExecuteEconomicOperationV1,
    };
    let client = network.client();
    let height = prior
        .checked_add(EXECUTION_CARRIER_BLOCKS)
        .ok_or_else(|| eyre!("economic admission control height overflow"))?;
    tick(&client, "economic refusal admission control").await?;
    observe_economic_height(network, height).await?;
    let (_, control) = finality::certified_block(network, &client, height).await?;
    let request = ExecuteEconomicOperationV1::new(operation)
        .map_err(|r| eyre!("could not encode the release operation {r:?}"))?;
    let transaction = submission::prepare_parliament_transaction(&client, [request]).await?;
    transaction.verify_signature()?;
    let wire = transaction.encode_wire_v1()?;
    let evidence = network
        .env_dir()
        .join("economic-evidence")
        .join(format!("admission-{height}"));
    std::fs::create_dir_all(&evidence)?;
    std::fs::write(evidence.join("signed-request.wire"), &wire)?;
    // The SDK's submission report formats queue errors as text. Preserve the
    // typed Norito envelope by sending the unchanged SDK-signed V1 frame.
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(OPERATION_TIMEOUT)
        .build()?;
    for (index, peer) in network.peers().iter().enumerate() {
        let mut response = http
            .post(format!("{}/v1/pipeline/transactions", peer.torii_url()))
            .header("Content-Type", "application/x-norito")
            .header("Accept", "application/x-norito")
            .body(wire.clone())
            .send()
            .await?;
        assert_eq!(response.status(), reqwest::StatusCode::BAD_REQUEST);
        const REJECT: &str = "PRTRY:RUNTIME_REJECTED";
        for (name, expected) in [
            ("content-type", "application/x-norito"),
            ("x-iroha-reject-code", REJECT),
        ] {
            let mut headers = response.headers().get_all(name).iter();
            assert!(headers.next().is_some_and(|value| value == expected));
            assert!(headers.next().is_none(), "ambiguous {name} header");
        }
        assert!(!response.headers().contains_key("retry-after"));
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            eyre::ensure!(
                chunk.len() <= 65_536 - body.len(),
                "oversized runtime refusal"
            );
            body.extend_from_slice(&chunk);
        }
        let refusal: iroha_torii_shared::ErrorEnvelope = norito::decode_canonical(&body)?;
        assert_eq!(refusal.code, "definition_inactive");
        let details = refusal
            .details
            .ok_or_else(|| eyre!("missing queue refusal details"))?;
        assert_eq!(details.reject_code.as_deref(), Some(REJECT));
        assert!(details.retry_after_seconds.is_none());
        let peer_client = peer.client();
        assert_eq!(current_height(&peer_client).await?, height);
        let (_, tip) = finality::certified_block(network, &peer_client, height).await?;
        assert_eq!(tip.context_id(), control.context_id());
        // Use one signed viewer for all seven routes at this control height.
        // The business ID also probes the empty petition docket at a known key.
        let facility = operation.facility;
        let business = operation.business;
        let mandate = operation.mandate;
        let id = operation.operation;
        let observer = peer_client.client().clone();
        let reads = read_on_dedicated_thread(move || {
            Ok((
                observer.get_economic_facility(facility)?,
                observer.get_economic_mandate(mandate)?,
                observer.get_economic_receipt(id)?,
                observer.get_economic_order(business)?,
                observer.get_economic_petition(facility, business)?,
                observer.get_economic_participation(facility)?,
                observer.get_own_economic_participation(facility)?,
            ))
        });
        let (head, origin, receipt, order, petition, participation, own) =
            tokio::time::timeout(OPERATION_TIMEOUT, reads).await??;
        assert_eq!(head.network, network.network_id());
        assert_eq!(head.height, height);
        assert_eq!(head.facility, facility);
        assert_eq!(&head.account, peer_client.client().account());
        assert_eq!(&head.account, transaction.authority());
        assert_eq!(head.claimable, 0);
        assert_eq!(origin.network, head.network);
        assert_eq!(origin.height, height);
        assert_eq!(origin.mandate, mandate);
        assert!(origin.summary.is_none());
        assert_eq!(receipt.network, head.network);
        assert_eq!(receipt.height, height);
        assert_eq!(receipt.operation, id);
        assert!(head.head.is_none() && receipt.receipt.is_none());
        assert_eq!(order.network, head.network);
        assert_eq!(order.height, height);
        assert_eq!(order.order, business);
        assert!(order.status.is_none());
        assert_eq!(petition.network, head.network);
        assert_eq!(petition.height, height);
        assert_eq!(petition.facility, facility);
        assert_eq!(petition.case, business);
        assert!(petition.docket.is_none());
        assert_eq!(participation.network, head.network);
        assert_eq!(participation.height, height);
        assert_eq!(participation.facility, facility);
        assert!(participation.report.is_none());
        assert_eq!(participation.refusal, Some(RefusalV1::Closed));
        assert_eq!(own.network, head.network);
        assert_eq!(own.height, height);
        assert_eq!(own.facility, facility);
        assert_eq!(own.account, head.account);
        assert!(own.assignment.is_none());
        std::fs::write(evidence.join(format!("refusal-{index}.nrt")), body)?;
    }
    Ok(height)
}
