#![cfg(feature = "privacy-release-evidence")]
#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! Four-peer DA/RBC, lifecycle, atomicity, nullifier replay, and restart gate
//! for the retained native Orchard and PQ-MASP production actions.

#[path = "common/privacy_exact12_network.rs"]
mod privacy_exact12_network;

use privacy_exact12_network::*;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eyre::{Result, WrapErr as _, ensure, eyre};
use integration_tests::sandbox;
use iroha::{
    client::Client,
    data_model::{
        Level,
        isi::{
            Grant, InstructionBox, Log, Mint, Register,
            privacy::{
                BootstrapPrivacyOrchardPoolV1, BootstrapPrivacyProofManagedPoolV1,
                RegisterPrivacyProtocolActivationV1, SubmitPrivacyProofV1,
            },
        },
        permission::Permission,
        prelude::{AccountId, AssetDefinitionId, AssetId, DomainId, Name, Quantity},
        privacy::{
            PrivacyCompiledProfileSnapshotV1, PrivacyConsensusLimitsV1, PrivacyPoolIdV1,
            PrivacyProofV1, PrivacyProtocolActivationRecordV1, PrivacyProtocolIdV1,
        },
        transaction::{SignedTransaction, TransactionBuilder},
    },
};
use iroha_core::{
    privacy::PRIVACY_MIN_ACTIVATION_DELAY_BLOCKS_V1,
    privacy_profiles::{CompiledPrivacyProfileV1, compiled_privacy_profile_v1},
    privacy_release_evidence::{
        PrivacyReleaseOrchardNetworkActionV1, PrivacyReleasePqMaspNetworkActionsV1,
        build_privacy_release_orchard_network_action_v1,
        build_privacy_release_pq_masp_network_actions_v1,
    },
};
use iroha_executor_data_model::permission::governance::CanEnactGovernance;
use iroha_test_network::init_instruction_registry;
use iroha_test_samples::{ALICE_ID, gen_account_in};
use tokio::time::{Instant, sleep, timeout};

const ORCHARD_PROTOCOL: PrivacyProtocolIdV1 = PrivacyProtocolIdV1::OrchardHalo2ActionsV1;
const PQ_MASP_PROTOCOL: PrivacyProtocolIdV1 = PrivacyProtocolIdV1::PqMaspStarkV0;
const PROVER_TIMEOUT: Duration = Duration::from_secs(900);
const RESTART_TIMEOUT: Duration = Duration::from_secs(120);

fn independently_resign_corrupted_proof(
    client: &Client,
    valid: &SignedTransaction,
) -> Result<SignedTransaction> {
    let (valid_intent, submission) = valid
        .privacy_transaction_intent_binding_if_present_v1()
        .wrap_err("scan canonical retained-native action before corruption")?
        .ok_or_else(|| eyre!("canonical action omitted its privacy submission"))?;
    let mut envelope = submission.envelope.clone();
    let proof = match &mut envelope.proof {
        PrivacyProofV1::OrchardHalo2ActionsV1(proof) | PrivacyProofV1::PqMaspStarkV0(proof) => {
            proof
        }
        _ => return Err(eyre!("canonical action carried a different proof variant")),
    };
    ensure!(
        proof.bytes.len() > 8,
        "canonical proof is too short to corrupt"
    );
    let interior = proof.bytes.len() / 2;
    proof.bytes[interior] ^= 0x01;
    envelope
        .validate_with_limits(&PrivacyConsensusLimitsV1::taira_default())
        .wrap_err("proof corruption must preserve the generic envelope contract")?;

    let corrupted = TransactionBuilder::from_payload(valid.payload().clone())
        .wrap_err("re-open canonical retained-native payload")?
        .with_instructions([SubmitPrivacyProofV1::new(envelope)])
        .try_sign(client.key_pair.private_key())
        .wrap_err("independently sign corrupted retained-native proof")?;
    corrupted
        .verify_signature()
        .wrap_err("verify independently signed corrupted transaction")?;
    let (corrupted_intent, _) = corrupted
        .privacy_transaction_intent_binding_if_present_v1()
        .wrap_err("corrupted action lost its transaction-intent binding")?
        .ok_or_else(|| eyre!("corrupted action omitted its privacy submission"))?;
    ensure!(
        corrupted_intent == valid_intent,
        "proof-only corruption changed the proof-independent transaction intent"
    );
    ensure!(
        corrupted.hash() != valid.hash(),
        "proof corruption did not change the signed transaction hash"
    );
    Ok(corrupted)
}

async fn wait_for_common_v2_subject(
    clients: &[Client],
    minimum_height: u64,
    context: &str,
) -> Result<()> {
    let deadline = Instant::now() + PEER_CONVERGENCE_TIMEOUT;
    let mut last_observed = Vec::new();
    loop {
        let mut subjects = Vec::with_capacity(clients.len());
        last_observed.clear();
        for (index, client) in clients.iter().enumerate() {
            match client.get_sumeragi_status() {
                Ok(status) => {
                    if let Err(error) = status.validate() {
                        last_observed.push(format!("peer {index}: invalid v2 status: {error}"));
                    } else if status.last_committed_height < minimum_height {
                        last_observed.push(format!(
                            "peer {index}: v2 height {} below {minimum_height}",
                            status.last_committed_height
                        ));
                    } else if let Some(subject) = status.last_committed_subject {
                        subjects.push(subject);
                        last_observed.push(format!(
                            "peer {index}: subject at height {}",
                            status.last_committed_height
                        ));
                    } else {
                        last_observed.push(format!("peer {index}: missing committed subject"));
                    }
                }
                Err(error) => last_observed.push(format!("peer {index}: status failed: {error}")),
            }
        }
        if subjects.len() == clients.len() && subjects.iter().all(|subject| *subject == subjects[0])
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(eyre!(
                "{context}: v2 DA/RBC committed subject did not converge within \
                 {PEER_CONVERGENCE_TIMEOUT:?}; {}",
                last_observed.join("; ")
            ));
        }
        sleep(POLL_INTERVAL).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn canonical_orchard_and_pq_masp_actions_survive_four_peer_da_replay_and_restart()
-> Result<()> {
    init_instruction_registry();
    let context =
        stringify!(canonical_orchard_and_pq_masp_actions_survive_four_peer_da_replay_and_restart);
    let privacy_domain = DomainId::try_new("privacy", "universal")?;
    let (reserve_account, _) = gen_account_in("privacy");
    let orchard_asset =
        AssetDefinitionId::new(privacy_domain.clone(), "orchard_note".parse::<Name>()?);
    let pq_asset = AssetDefinitionId::new(privacy_domain.clone(), "pq_note".parse::<Name>()?);
    let orchard_asset_at_alice = AssetId::new(orchard_asset.clone(), ALICE_ID.clone());
    let orchard_asset_at_reserve = AssetId::new(orchard_asset.clone(), reserve_account.clone());
    let builder = exact12_network_builder(
        &privacy_domain,
        &reserve_account,
        &[orchard_asset.clone(), pq_asset.clone()],
        &orchard_asset_at_alice,
    );
    let Some(network) = sandbox::start_network_async_or_skip(builder, context).await? else {
        return Ok(());
    };

    let result: Result<()> = async {
        ensure!(
            network.peers().len() == 4,
            "retained-native DA gate requires exactly four peers"
        );
        network
            .ensure_blocks_with(|height| height.total >= 1)
            .await?;
        let client = bounded_client(network.client());
        let all_clients = network
            .peers()
            .iter()
            .map(|peer| bounded_client(peer.client()))
            .collect::<Vec<_>>();
        let genesis_hash = canonical_genesis_hash(&client)?;
        let orchard_compiled = compiled_privacy_profile_v1(ORCHARD_PROTOCOL)
            .wrap_err("load canonical Orchard compiled profile")?;
        let pq_compiled = compiled_privacy_profile_v1(PQ_MASP_PROTOCOL)
            .wrap_err("load canonical PQ-MASP compiled profile")?;
        let orchard_snapshot: PrivacyCompiledProfileSnapshotV1 = orchard_compiled.into();
        let pq_snapshot: PrivacyCompiledProfileSnapshotV1 = pq_compiled.into();

        submit_instructions(
            &client,
            vec![
                Grant::account_permission(
                    Permission::from(CanEnactGovernance),
                    client.account.clone(),
                )
                .into(),
            ],
            "grant CanEnactGovernance",
        )
        .await?;

        let registration_height = next_incoming_height(&client)?;
        let activation_height = registration_height
            .checked_add(PRIVACY_MIN_ACTIVATION_DELAY_BLOCKS_V1)
            .ok_or_else(|| eyre!("retained-native activation height overflowed"))?;
        let orchard_proposed =
            proposed_activation(orchard_compiled, registration_height, activation_height);
        let pq_proposed = proposed_activation(pq_compiled, registration_height, activation_height);
        submit_instructions(
            &client,
            vec![
                RegisterPrivacyProtocolActivationV1::new(orchard_proposed).into(),
                RegisterPrivacyProtocolActivationV1::new(pq_proposed).into(),
            ],
            "register exact Orchard and PQ-MASP activations",
        )
        .await?;
        let proposed_expectations = [
            ProtocolExpectationV1 {
                protocol: ORCHARD_PROTOCOL,
                compiled: orchard_snapshot,
                activation: Some(orchard_proposed),
            },
            ProtocolExpectationV1 {
                protocol: PQ_MASP_PROTOCOL,
                compiled: pq_snapshot,
                activation: Some(pq_proposed),
            },
        ];
        wait_for_all_peer_protocols(
            &network,
            registration_height,
            &proposed_expectations,
            ExactRowsObservation::WithHeight,
            "exact proposed retained-native lifecycles",
        )
        .await?;

        let creation_time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .wrap_err("system clock is before the Unix epoch")?;
        let signing_key = client.key_pair.private_key().clone();
        let pre_orchard_context = action_context(
            &client,
            genesis_hash,
            creation_time + Duration::from_millis(1),
            101,
        );
        let final_orchard_context = action_context(
            &client,
            genesis_hash,
            creation_time + Duration::from_millis(2),
            102,
        );
        let pre_pq_context = action_context(
            &client,
            genesis_hash,
            creation_time + Duration::from_millis(3),
            103,
        );
        let final_pq_context = action_context(
            &client,
            genesis_hash,
            creation_time + Duration::from_millis(4),
            104,
        );
        let replay_pq_context = action_context(
            &client,
            genesis_hash,
            creation_time + Duration::from_millis(5),
            105,
        );
        let post_restart_replay_pq_context = action_context(
            &client,
            genesis_hash,
            creation_time + Duration::from_millis(6),
            106,
        );
        let orchard_pool = PrivacyPoolIdV1::new([0x41; 32]);
        let reserve_for_builder = reserve_account.clone();
        let orchard_asset_for_builder = orchard_asset.clone();
        let build_actions = tokio::task::spawn_blocking(move || {
            let pre_orchard = build_privacy_release_orchard_network_action_v1(
                pre_orchard_context,
                orchard_pool,
                orchard_asset_for_builder.clone(),
                reserve_for_builder.clone(),
                activation_height.saturating_add(1_000),
                [0x31; 32],
                &signing_key,
            )
            .map_err(|error| eyre!("build pre-activation Orchard action: {error:?}"))?;
            let final_orchard = build_privacy_release_orchard_network_action_v1(
                final_orchard_context,
                orchard_pool,
                orchard_asset_for_builder,
                reserve_for_builder,
                activation_height.saturating_add(1_000),
                [0x32; 32],
                &signing_key,
            )
            .map_err(|error| eyre!("build final Orchard action: {error:?}"))?;
            let pq_actions = build_privacy_release_pq_masp_network_actions_v1(
                pre_pq_context,
                final_pq_context,
                replay_pq_context,
                post_restart_replay_pq_context,
                [0x50; 32],
                &signing_key,
            )
            .map_err(|error| eyre!("build PQ-MASP network actions: {error:?}"))?;
            Ok::<_, eyre::Report>((pre_orchard, final_orchard, pq_actions))
        });
        let (pre_orchard, final_orchard, pq_actions): (
            PrivacyReleaseOrchardNetworkActionV1,
            PrivacyReleaseOrchardNetworkActionV1,
            PrivacyReleasePqMaspNetworkActionsV1,
        ) = timeout(PROVER_TIMEOUT, build_actions)
            .await
            .map_err(|_| eyre!("retained-native action proving exceeded {PROVER_TIMEOUT:?}"))?
            .map_err(|error| eyre!("retained-native prover task failed: {error}"))??;
        ensure!(
            pre_orchard.bootstrap == final_orchard.bootstrap,
            "Orchard fixtures disagree on the governed pool bootstrap"
        );
        ensure!(
            pq_actions.bootstrap.asset_definition_id() == &pq_asset,
            "PQ-MASP fixture asset differs from the genesis asset"
        );
        ensure!(
            pre_orchard.transaction.hash() != final_orchard.transaction.hash(),
            "pre-activation and final Orchard actions must be distinct"
        );

        let advance_target = activation_height
            .checked_sub(3)
            .ok_or_else(|| eyre!("activation height lacks two probe predecessors"))?;
        timeout(
            ACTIVATION_ADVANCE_TIMEOUT,
            advance_to_exact_height(
                &client,
                advance_target,
                "Orchard/PQ-MASP activation advance",
                "advance retained-native activation height",
            ),
        )
        .await
        .map_err(|_| {
            eyre!("advancing through the activation lead exceeded {ACTIVATION_ADVANCE_TIMEOUT:?}")
        })??;

        let pre_orchard_error = submit_signed_transaction(
            &client,
            &pre_orchard.transaction,
            "valid Orchard action before activation must reject",
        )
        .await
        .expect_err("valid Orchard action was admitted before activation");
        ensure!(
            error_chain_contains(&pre_orchard_error, "activation is not active"),
            "pre-activation Orchard rejection had wrong reason: {pre_orchard_error:?}"
        );
        let pre_pq_error = submit_signed_transaction(
            &client,
            &pq_actions.preactivation_transaction,
            "valid PQ-MASP action before activation must reject",
        )
        .await
        .expect_err("valid PQ-MASP action was admitted before activation");
        ensure!(
            error_chain_contains(&pre_pq_error, "activation is not active"),
            "pre-activation PQ-MASP rejection had wrong reason: {pre_pq_error:?}"
        );
        wait_for_transaction_result_on_peers(
            &all_clients,
            &pre_orchard.transaction,
            false,
            "pre-activation Orchard rejection convergence",
        )
        .await?;
        wait_for_transaction_result_on_peers(
            &all_clients,
            &pq_actions.preactivation_transaction,
            false,
            "pre-activation PQ-MASP rejection convergence",
        )
        .await?;
        wait_for_asset_quantities(
            &all_clients,
            &[
                orchard_asset_at_alice.clone(),
                orchard_asset_at_reserve.clone(),
            ],
            &[Some(Quantity::from(100_u32)), None],
            "pre-activation rejections must preserve public bridge balances",
        )
        .await?;

        submit_instructions(
            &client,
            vec![
                Log::new(
                    Level::INFO,
                    format!("exact Orchard/PQ-MASP activation block {activation_height}"),
                )
                .into(),
            ],
            "commit exact retained-native activation block",
        )
        .await?;
        let orchard_active =
            active_activation(orchard_compiled, registration_height, activation_height);
        let pq_active = active_activation(pq_compiled, registration_height, activation_height);
        let active_expectations = [
            ProtocolExpectationV1 {
                protocol: ORCHARD_PROTOCOL,
                compiled: orchard_snapshot,
                activation: Some(orchard_active),
            },
            ProtocolExpectationV1 {
                protocol: PQ_MASP_PROTOCOL,
                compiled: pq_snapshot,
                activation: Some(pq_active),
            },
        ];
        wait_for_all_peer_protocols(
            &network,
            activation_height,
            &active_expectations,
            ExactRowsObservation::WithHeight,
            "exact active retained-native lifecycles",
        )
        .await?;

        submit_instructions(
            &client,
            vec![
                BootstrapPrivacyOrchardPoolV1::new(final_orchard.bootstrap.clone()).into(),
                BootstrapPrivacyProofManagedPoolV1::new(pq_actions.bootstrap.clone()).into(),
            ],
            "bootstrap authoritative Orchard and PQ-MASP pools",
        )
        .await?;
        let bootstrap_height = client
            .get_privacy_capabilities()
            .wrap_err("query height after retained-native bootstraps")?
            .committed_height;
        wait_for_asset_quantities(
            &all_clients,
            &[
                orchard_asset_at_alice.clone(),
                orchard_asset_at_reserve.clone(),
            ],
            &[Some(Quantity::from(100_u32)), None],
            "pool bootstrap must preserve public bridge balances",
        )
        .await?;

        let corrupted_orchard =
            independently_resign_corrupted_proof(&client, &final_orchard.transaction)?;
        let corrupted_pq =
            independently_resign_corrupted_proof(&client, &pq_actions.canonical_transaction)?;
        let corrupted_orchard_error = submit_signed_transaction(
            &client,
            &corrupted_orchard,
            "independently signed Orchard proof corruption must reject",
        )
        .await
        .expect_err("corrupted Orchard proof was accepted");
        ensure!(
            error_chain_contains(
                &corrupted_orchard_error,
                "native orchard verification failed"
            ),
            "corrupted Orchard proof rejected for wrong reason: {corrupted_orchard_error:?}"
        );
        let corrupted_pq_error = submit_signed_transaction(
            &client,
            &corrupted_pq,
            "independently signed PQ-MASP proof corruption must reject",
        )
        .await
        .expect_err("corrupted PQ-MASP proof was accepted");
        ensure!(
            error_chain_contains(&corrupted_pq_error, "native pq-masp verification failed"),
            "corrupted PQ-MASP proof rejected for wrong reason: {corrupted_pq_error:?}"
        );
        wait_for_transaction_result_on_peers(
            &all_clients,
            &corrupted_orchard,
            false,
            "corrupted Orchard rejection convergence",
        )
        .await?;
        wait_for_transaction_result_on_peers(
            &all_clients,
            &corrupted_pq,
            false,
            "corrupted PQ-MASP rejection convergence",
        )
        .await?;
        wait_for_asset_quantities(
            &all_clients,
            &[
                orchard_asset_at_alice.clone(),
                orchard_asset_at_reserve.clone(),
            ],
            &[Some(Quantity::from(100_u32)), None],
            "proof failures must preserve every public bridge balance",
        )
        .await?;
        ensure!(
            client
                .get_privacy_capabilities()
                .wrap_err("query height after corruption rejections")?
                .committed_height
                >= bootstrap_height.saturating_add(2),
            "both rejected proof transactions must reach canonical finality"
        );

        let restart_index = network.peers().len() - 1;
        let restart_peer = network.peers()[restart_index].clone();
        let config_layers = network.config_layers().collect::<Vec<_>>();
        ensure!(
            restart_peer.shutdown_if_started().await,
            "selected retained-native peer was not running before restart coverage"
        );
        let healthy_clients = network
            .peers()
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != restart_index)
            .map(|(_, peer)| bounded_client(peer.client()))
            .collect::<Vec<_>>();

        submit_signed_transaction(
            &client,
            &final_orchard.transaction,
            "submit canonical active Orchard action through DA/RBC",
        )
        .await?;
        wait_for_transaction_result_on_peers(
            &healthy_clients,
            &final_orchard.transaction,
            true,
            "healthy-peer Orchard finality",
        )
        .await?;
        submit_signed_transaction(
            &client,
            &pq_actions.canonical_transaction,
            "submit canonical active PQ-MASP action through DA/RBC",
        )
        .await?;
        wait_for_transaction_result_on_peers(
            &healthy_clients,
            &pq_actions.canonical_transaction,
            true,
            "healthy-peer PQ-MASP finality",
        )
        .await?;
        wait_for_asset_quantities(
            &healthy_clients,
            &[
                orchard_asset_at_alice.clone(),
                orchard_asset_at_reserve.clone(),
            ],
            &[Some(Quantity::from(83_u32)), Some(Quantity::from(17_u32))],
            "canonical Orchard deposit must apply atomically",
        )
        .await?;

        let pq_replay_error = submit_signed_transaction(
            &client,
            &pq_actions.replay_transaction,
            "independently proved stable-nullifier replay must reject",
        )
        .await
        .expect_err("independently proved PQ-MASP nullifier replay was accepted");
        ensure!(
            error_chain_contains(
                &pq_replay_error,
                "proof-managed nullifier was already consumed"
            ),
            "PQ-MASP nullifier replay rejected for wrong reason: {pq_replay_error:?}"
        );
        wait_for_transaction_result_on_peers(
            &healthy_clients,
            &pq_actions.replay_transaction,
            false,
            "stable-nullifier replay rejection convergence",
        )
        .await?;
        wait_for_asset_quantities(
            &healthy_clients,
            &[
                orchard_asset_at_alice.clone(),
                orchard_asset_at_reserve.clone(),
            ],
            &[Some(Quantity::from(83_u32)), Some(Quantity::from(17_u32))],
            "nullifier replay must preserve post-Orchard state",
        )
        .await?;

        let finalized_height = client
            .get_privacy_capabilities()
            .wrap_err("query height before exact retained-native replays")?
            .committed_height;
        for (label, transaction) in [
            ("Orchard", &final_orchard.transaction),
            ("PQ-MASP", &pq_actions.canonical_transaction),
        ] {
            let replay_error = client
                .submit_transaction(transaction)
                .expect_err("exact retained-native transaction replay was accepted");
            ensure!(
                is_exact_transaction_replay(&replay_error),
                "exact {label} replay rejected for wrong reason: {replay_error:?}"
            );
            let observed_height = client
                .get_privacy_capabilities()
                .wrap_err_with(|| format!("query height after exact {label} replay"))?
                .committed_height;
            ensure!(
                observed_height == finalized_height,
                "exact {label} replay committed height {observed_height}, expected unchanged \
                 height {finalized_height}"
            );
        }
        wait_for_common_v2_subject(
            &healthy_clients,
            finalized_height,
            "healthy-peer retained-native DA/RBC subject",
        )
        .await?;

        timeout(
            RESTART_TIMEOUT,
            restart_peer.start_checked(config_layers.iter(), None),
        )
        .await
        .map_err(|_| eyre!("retained-native peer restart exceeded {RESTART_TIMEOUT:?}"))?
        .wrap_err("restart retained-native peer")?;
        wait_for_all_peer_protocols(
            &network,
            finalized_height,
            &active_expectations,
            ExactRowsObservation::WithHeight,
            "post-restart active retained-native lifecycles",
        )
        .await?;
        let recovered_clients = network
            .peers()
            .iter()
            .map(|peer| bounded_client(peer.client()))
            .collect::<Vec<_>>();
        let restarted_client = bounded_client(restart_peer.client());
        let post_restart_replay_error = submit_signed_transaction(
            &restarted_client,
            &pq_actions.post_restart_replay_transaction,
            "fresh stable-nullifier replay through restarted peer must reject",
        )
        .await
        .expect_err("fresh post-restart PQ-MASP nullifier replay was accepted");
        ensure!(
            error_chain_contains(
                &post_restart_replay_error,
                "proof-managed nullifier was already consumed"
            ),
            "post-restart PQ-MASP replay rejected for wrong reason: \
             {post_restart_replay_error:?}"
        );
        wait_for_transaction_result_on_peers(
            &recovered_clients,
            &pq_actions.post_restart_replay_transaction,
            false,
            "fresh post-restart PQ-MASP replay convergence",
        )
        .await?;
        let post_restart_replay_height = restarted_client
            .get_privacy_capabilities()
            .wrap_err("query height after fresh post-restart PQ-MASP replay")?
            .committed_height;
        ensure!(
            post_restart_replay_height > finalized_height,
            "fresh post-restart PQ-MASP replay was not finalized: height remained \
             {post_restart_replay_height}"
        );
        for (transaction, expected_success, label) in [
            (&final_orchard.transaction, true, "canonical Orchard"),
            (&pq_actions.canonical_transaction, true, "canonical PQ-MASP"),
            (
                &pq_actions.replay_transaction,
                false,
                "PQ-MASP nullifier replay",
            ),
            (&corrupted_orchard, false, "corrupted Orchard"),
            (&corrupted_pq, false, "corrupted PQ-MASP"),
        ] {
            wait_for_transaction_result_on_peers(
                &recovered_clients,
                transaction,
                expected_success,
                &format!("post-restart {label} visibility"),
            )
            .await?;
        }
        wait_for_asset_quantities(
            &recovered_clients,
            &[orchard_asset_at_alice, orchard_asset_at_reserve],
            &[Some(Quantity::from(83_u32)), Some(Quantity::from(17_u32))],
            "post-restart authoritative Orchard state",
        )
        .await?;
        wait_for_common_v2_subject(
            &recovered_clients,
            post_restart_replay_height,
            "post-restart retained-native DA/RBC subject",
        )
        .await?;
        ensure!(
            canonical_genesis_hash(&bounded_client(restart_peer.client()))? == genesis_hash,
            "restarted peer derived a different canonical genesis hash"
        );
        Ok(())
    }
    .await;

    network.shutdown().await;
    result
}
