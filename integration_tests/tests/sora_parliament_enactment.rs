//! Shared real four-validator network builders and signed fee funding for the Parliament corridors.
//! All transitions are submitted as signed transactions; there is no direct certificate/state setup.
use super::*;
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
pub async fn fund_citizen_fees(
    network: &iroha_test_network::Network,
    client: &Client,
    citizens: &[AccountId],
) -> Result<()> {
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
    for batch in citizens.chunks(transfers_per_transaction) {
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
    Ok(())
}

/// The default selection has no economic binding. Each validator must refuse
/// the signed envelope at admission, before any block can carry it (§5.2).
/// The funded exercise separately verifies a committed execution refusal.
pub async fn assert_economic_release_refused(
    network: &iroha_test_network::Network,
    operation: &iroha_data_model::governance::economics::OperationV1,
) -> Result<u64> {
    use iroha_data_model::isi::producer_finance::ExecuteEconomicOperationV1;
    let client = network.client();
    let height = tick(&client, "economic refusal admission control").await?;
    network.ensure_blocks(height).await?;
    let (_, control) = finality::certified_block(network, &client, height).await?;
    let request = ExecuteEconomicOperationV1::new(operation)
        .map_err(|r| eyre!("could not encode the release operation {r:?}"))?;
    let transaction = submission::prepare_parliament_transaction(&client, [request]).await?;
    transaction.verify_signature()?;
    let wire = transaction.encode_wire_v1()?;
    // The SDK's submission report formats queue errors as text. Preserve the
    // typed Norito envelope by sending the unchanged SDK-signed V1 frame.
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(OPERATION_TIMEOUT)
        .build()?;
    for peer in network.peers() {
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
        let facility = operation.facility;
        let id = operation.operation;
        let observer = peer_client.client().clone();
        let head =
            read_on_dedicated_thread(move || observer.get_economic_facility(facility)).await?;
        let observer = peer_client.client().clone();
        let receipt = read_on_dedicated_thread(move || observer.get_economic_receipt(id)).await?;
        assert_eq!(head.height, height);
        assert_eq!(receipt.height, height);
        assert_eq!(head.network, receipt.network);
        assert!(head.head.is_none() && receipt.receipt.is_none());
    }
    Ok(height)
}
