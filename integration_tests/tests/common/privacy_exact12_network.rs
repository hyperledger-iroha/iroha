use std::{
    num::{NonZeroU32, NonZeroU64},
    time::Duration,
};

use eyre::{Result, WrapErr as _, ensure, eyre};
use integration_tests::sandbox;
use iroha::{
    client::Client,
    data_model::{
        Level,
        account::Account,
        asset::AssetDefinition,
        domain::Domain,
        isi::{InstructionBox, Log, Mint, Register, SetParameter},
        metadata::Metadata,
        parameter::{Parameter, TransactionParameter},
        prelude::{AssetId, FindAssets, Identifiable, Quantity, QueryBuilderExt},
        privacy::{
            PrivacyActiveLifecycleV1, PrivacyCapabilityRowV1, PrivacyCapabilitySnapshotV1,
            PrivacyCompiledProfileResultV1, PrivacyCompiledProfileSnapshotV1,
            PrivacyProposedLifecycleV1, PrivacyProtocolActivationRecordV1, PrivacyProtocolIdV1,
            PrivacyProtocolLifecycleV1,
        },
        query::{block::prelude::FindBlocks, transaction::prelude::FindTransactions},
        transaction::{FeePaymentIntent, SignedTransaction, TransactionEntrypoint},
    },
};
use iroha_core::{
    privacy_profiles::CompiledPrivacyProfileV1,
    privacy_release_evidence::PrivacyReleaseTransactionContextV1,
};
use iroha_test_network::NetworkBuilder;
use tokio::time::{Instant, sleep, timeout};

pub(crate) const SUBMISSION_TIMEOUT: Duration = Duration::from_secs(180);
pub(crate) const PEER_CONVERGENCE_TIMEOUT: Duration = Duration::from_secs(180);
pub(crate) const ACTIVATION_ADVANCE_TIMEOUT: Duration = Duration::from_secs(240);
pub(crate) const TEST_BLOCK_CADENCE: Duration = Duration::from_millis(100);
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(250);
const ACTION_TTL: Duration = Duration::from_secs(7_200);
const TRANSACTION_BUDGET_BYTES: u64 = 32 * 1024 * 1024;
const TORII_CONTENT_BUDGET_BYTES: i64 = 128 * 1024 * 1024;
const NETWORK_FRAME_BUDGET_BYTES: i64 = 128 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(crate) struct ProtocolExpectationV1 {
    pub(crate) protocol: PrivacyProtocolIdV1,
    pub(crate) compiled: PrivacyCompiledProfileSnapshotV1,
    pub(crate) activation: Option<PrivacyProtocolActivationRecordV1>,
}

#[derive(Clone, Copy)]
pub(crate) enum ExactRowsObservation {
    WithHeight,
    WithoutHeight,
}

pub(crate) fn bounded_client(mut client: Client) -> Client {
    client.transaction_status_timeout = SUBMISSION_TIMEOUT;
    client.torii_request_timeout = Duration::from_secs(45);
    client
}

pub(crate) fn no_fee() -> FeePaymentIntent {
    FeePaymentIntent::authority(Vec::new(), None)
}

pub(crate) fn action_context(
    client: &Client,
    genesis_hash: [u8; 32],
    creation_time: Duration,
    nonce: u32,
) -> PrivacyReleaseTransactionContextV1 {
    PrivacyReleaseTransactionContextV1 {
        chain_id: client.chain.clone(),
        authority: client.account.clone(),
        creation_time,
        time_to_live: Some(ACTION_TTL),
        nonce: NonZeroU32::new(nonce),
        fee_payment: no_fee(),
        metadata: Metadata::default(),
        genesis_hash,
    }
}

pub(crate) fn exact12_network_builder(
    privacy_domain: &iroha::data_model::prelude::DomainId,
    reserve_account: &iroha::data_model::prelude::AccountId,
    asset_definitions: &[iroha::data_model::prelude::AssetDefinitionId],
    initial_asset: &AssetId,
) -> NetworkBuilder {
    let transaction_budget =
        NonZeroU64::new(TRANSACTION_BUDGET_BYTES).expect("fixed transaction budget is nonzero");
    let mut builder = NetworkBuilder::new()
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        .with_block_cadence(TEST_BLOCK_CADENCE)
        .with_permissioned_consensus()
        .with_config_layer(|layer| {
            layer
                .write(["torii", "max_content_len"], TORII_CONTENT_BUDGET_BYTES)
                .write(["network", "max_frame_bytes"], NETWORK_FRAME_BUDGET_BYTES)
                .write(
                    ["network", "max_frame_bytes_consensus"],
                    NETWORK_FRAME_BUDGET_BYTES,
                )
                .write(
                    ["network", "max_frame_bytes_control"],
                    NETWORK_FRAME_BUDGET_BYTES,
                )
                .write(
                    ["network", "max_frame_bytes_block_sync"],
                    NETWORK_FRAME_BUDGET_BYTES,
                )
                .write(
                    ["network", "max_frame_bytes_other"],
                    NETWORK_FRAME_BUDGET_BYTES,
                )
                .write(
                    ["network", "max_frame_bytes_tx_gossip"],
                    NETWORK_FRAME_BUDGET_BYTES,
                );
        })
        .with_genesis_instruction(SetParameter::new(Parameter::Transaction(
            TransactionParameter::MaxTxBytes(transaction_budget),
        )))
        .with_genesis_instruction(SetParameter::new(Parameter::Transaction(
            TransactionParameter::MaxDecompressedBytes(transaction_budget),
        )))
        .with_genesis_instruction(Register::domain(Domain::new(privacy_domain.clone())))
        .with_genesis_instruction(Register::account(Account::new(reserve_account.clone())));
    for asset_definition in asset_definitions {
        builder = builder.with_genesis_instruction(Register::asset_definition(
            AssetDefinition::numeric(asset_definition.clone())
                .with_name(asset_definition.name().to_string()),
        ));
    }
    builder.with_genesis_instruction(Mint::asset_quantity(100_u32, initial_asset.clone()))
}

pub(crate) fn error_chain_contains(error: &eyre::Report, needle: &str) -> bool {
    let needle = needle.to_ascii_lowercase();
    error
        .chain()
        .any(|cause| cause.to_string().to_ascii_lowercase().contains(&needle))
}

pub(crate) fn error_chain_contains_any(error: &eyre::Report, needles: &[&str]) -> bool {
    needles
        .iter()
        .any(|needle| error_chain_contains(error, needle))
}

pub(crate) fn is_exact_transaction_replay(error: &eyre::Report) -> bool {
    error_chain_contains_any(
        error,
        &[
            "prtry:already_committed",
            "prtry:already_enqueued",
            "already_committed",
            "already_enqueued",
            "transaction already committed",
            "transaction already present in the queue",
        ],
    )
}

fn protocol_row(
    snapshot: &PrivacyCapabilitySnapshotV1,
    protocol: PrivacyProtocolIdV1,
) -> Result<PrivacyCapabilityRowV1> {
    snapshot
        .protocols
        .iter()
        .copied()
        .find(|row| row.protocol_id == protocol)
        .ok_or_else(|| eyre!("canonical capability snapshot omitted {protocol:?}"))
}

fn assert_protocol_expectations(
    snapshot: &PrivacyCapabilitySnapshotV1,
    expectations: &[ProtocolExpectationV1],
    context: &str,
) -> Result<()> {
    snapshot
        .validate()
        .wrap_err_with(|| format!("{context}: invalid capability snapshot"))?;
    for expected in expectations {
        let row = protocol_row(snapshot, expected.protocol)?;
        ensure!(
            row.compiled_profile == PrivacyCompiledProfileResultV1::Available(expected.compiled),
            "{context}: {:?} compiled profile drifted: {:?}",
            expected.protocol,
            row.compiled_profile
        );
        ensure!(
            row.activation == expected.activation,
            "{context}: {:?} lifecycle mismatch: expected {:?}, got {:?}",
            expected.protocol,
            expected.activation,
            row.activation
        );
    }
    Ok(())
}

pub(crate) async fn wait_for_all_peer_protocols(
    network: &sandbox::SerializedNetwork,
    minimum_height: u64,
    expectations: &[ProtocolExpectationV1],
    observation: ExactRowsObservation,
    context: &str,
) -> Result<Vec<PrivacyCapabilitySnapshotV1>> {
    let deadline = Instant::now() + PEER_CONVERGENCE_TIMEOUT;
    let mut last_observed = Vec::new();
    loop {
        let mut snapshots = Vec::with_capacity(network.peers().len());
        last_observed.clear();
        for (index, peer) in network.peers().iter().enumerate() {
            let client = bounded_client(peer.client());
            match client.get_privacy_capabilities() {
                Ok(snapshot) if snapshot.committed_height >= minimum_height => {
                    match assert_protocol_expectations(&snapshot, expectations, context) {
                        Ok(()) => {
                            match observation {
                                ExactRowsObservation::WithHeight => last_observed.push(format!(
                                    "peer {index}: exact rows at height {}",
                                    snapshot.committed_height
                                )),
                                ExactRowsObservation::WithoutHeight => {
                                    last_observed.push(format!("peer {index}: exact rows"));
                                }
                            }
                            snapshots.push(snapshot);
                        }
                        Err(error) => last_observed.push(format!(
                            "peer {index}: height={}, row mismatch: {error}",
                            snapshot.committed_height
                        )),
                    }
                }
                Ok(snapshot) => last_observed.push(format!(
                    "peer {index}: height={} below {minimum_height}",
                    snapshot.committed_height
                )),
                Err(error) => last_observed.push(format!("peer {index}: query failed: {error}")),
            }
        }
        if snapshots.len() == network.peers().len() {
            return Ok(snapshots);
        }
        if Instant::now() >= deadline {
            return Err(eyre!(
                "{context}: peers did not converge within {PEER_CONVERGENCE_TIMEOUT:?}; {}",
                last_observed.join("; ")
            ));
        }
        sleep(POLL_INTERVAL).await;
    }
}

pub(crate) fn canonical_genesis_hash(client: &Client) -> Result<[u8; 32]> {
    let blocks = client
        .query(FindBlocks)
        .execute_all()
        .wrap_err("query committed blocks for canonical genesis binding")?;
    let genesis = blocks
        .iter()
        .filter(|block| block.header().prev_block_hash().is_none())
        .collect::<Vec<_>>();
    ensure!(
        genesis.len() == 1,
        "FindBlocks must contain exactly one canonical genesis block, got {}",
        genesis.len()
    );
    let hash = *genesis[0].header().hash().as_ref();
    ensure!(hash != [0; 32], "canonical genesis hash must be nonzero");
    Ok(hash)
}

pub(crate) fn next_incoming_height(client: &Client) -> Result<u64> {
    client
        .get_privacy_capabilities()
        .wrap_err("query committed height before governed transaction")?
        .committed_height
        .checked_add(1)
        .ok_or_else(|| eyre!("incoming privacy height overflowed"))
}

pub(crate) fn proposed_activation(
    compiled: CompiledPrivacyProfileV1,
    proposed_at_height: u64,
    activate_at_height: u64,
) -> PrivacyProtocolActivationRecordV1 {
    compiled.activation_record(PrivacyProtocolLifecycleV1::Proposed(
        PrivacyProposedLifecycleV1 {
            proposed_at_height,
            activate_at_height,
        },
    ))
}

pub(crate) fn active_activation(
    compiled: CompiledPrivacyProfileV1,
    proposed_at_height: u64,
    activated_at_height: u64,
) -> PrivacyProtocolActivationRecordV1 {
    compiled.activation_record(PrivacyProtocolLifecycleV1::Active(
        PrivacyActiveLifecycleV1 {
            proposed_at_height,
            activated_at_height,
            state_since_height: activated_at_height,
        },
    ))
}

pub(crate) async fn submit_instructions(
    client: &Client,
    instructions: Vec<InstructionBox>,
    context: &str,
) -> Result<iroha_crypto::HashOf<SignedTransaction>> {
    let client = client.clone();
    timeout(
        SUBMISSION_TIMEOUT,
        tokio::task::spawn_blocking(move || client.submit_all_blocking(instructions, no_fee())),
    )
    .await
    .map_err(|_| eyre!("{context}: submission exceeded {SUBMISSION_TIMEOUT:?}"))?
    .map_err(|error| eyre!("{context}: submission task failed: {error}"))?
    .wrap_err_with(|| context.to_owned())
}

pub(crate) async fn submit_signed_transaction(
    client: &Client,
    transaction: &SignedTransaction,
    context: &str,
) -> Result<iroha_crypto::HashOf<SignedTransaction>> {
    let client = client.clone();
    let transaction = transaction.clone();
    timeout(
        SUBMISSION_TIMEOUT,
        tokio::task::spawn_blocking(move || client.submit_transaction_blocking(&transaction)),
    )
    .await
    .map_err(|_| eyre!("{context}: signed transaction exceeded {SUBMISSION_TIMEOUT:?}"))?
    .map_err(|error| eyre!("{context}: submission task failed: {error}"))?
    .wrap_err_with(|| context.to_owned())
}

pub(crate) async fn advance_to_exact_height(
    client: &Client,
    target_height: u64,
    log_prefix: &str,
    submission_context: &str,
) -> Result<()> {
    let start = client
        .get_privacy_capabilities()
        .wrap_err("query height before deterministic activation advance")?
        .committed_height;
    ensure!(
        start <= target_height,
        "cannot advance backwards from height {start} to {target_height}"
    );
    for incoming_height in start.saturating_add(1)..=target_height {
        submit_instructions(
            client,
            vec![Log::new(Level::INFO, format!("{log_prefix} {incoming_height}")).into()],
            submission_context,
        )
        .await?;
    }
    let observed = client
        .get_privacy_capabilities()
        .wrap_err("query height after deterministic activation advance")?
        .committed_height;
    ensure!(
        observed == target_height,
        "activation advance landed at {observed}, expected {target_height}"
    );
    Ok(())
}

fn exact_transaction_result(
    client: &Client,
    transaction: &SignedTransaction,
) -> Result<Option<bool>> {
    let expected_hash = transaction.hash_as_entrypoint();
    let expected_entrypoint = TransactionEntrypoint::External(transaction.clone());
    let transactions = client
        .query(FindTransactions::new())
        .execute_all()
        .wrap_err("query finalized transactions")?;
    let Some(committed) = transactions
        .iter()
        .find(|committed| committed.entrypoint_hash() == &expected_hash)
    else {
        return Ok(None);
    };
    ensure!(
        committed.entrypoint() == &expected_entrypoint,
        "entrypoint hash matched different transaction bytes"
    );
    Ok(Some(committed.result().0.is_ok()))
}

pub(crate) async fn wait_for_transaction_result_on_peers(
    clients: &[Client],
    transaction: &SignedTransaction,
    expected_success: bool,
    context: &str,
) -> Result<()> {
    let deadline = Instant::now() + PEER_CONVERGENCE_TIMEOUT;
    let mut last_observed = Vec::new();
    loop {
        let mut matching = 0_usize;
        last_observed.clear();
        for (index, client) in clients.iter().enumerate() {
            match exact_transaction_result(client, transaction) {
                Ok(Some(success)) if success == expected_success => {
                    matching += 1;
                    last_observed.push(format!("peer {index}: expected result visible"));
                }
                Ok(Some(success)) => last_observed.push(format!(
                    "peer {index}: result success={success}, expected {expected_success}"
                )),
                Ok(None) => last_observed.push(format!("peer {index}: transaction absent")),
                Err(error) => last_observed.push(format!("peer {index}: {error}")),
            }
        }
        if matching == clients.len() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(eyre!(
                "{context}: transaction result did not converge within \
                 {PEER_CONVERGENCE_TIMEOUT:?}; {}",
                last_observed.join("; ")
            ));
        }
        sleep(POLL_INTERVAL).await;
    }
}

fn asset_quantities(client: &Client, asset_ids: &[AssetId]) -> Result<Vec<Option<Quantity>>> {
    let assets = client
        .query(FindAssets::new())
        .execute_all()
        .wrap_err("query exact asset snapshot")?;
    Ok(asset_ids
        .iter()
        .map(|asset_id| {
            assets
                .iter()
                .find(|asset| asset.id() == asset_id)
                .map(|asset| asset.value().clone())
        })
        .collect())
}

pub(crate) async fn wait_for_asset_quantities(
    clients: &[Client],
    asset_ids: &[AssetId],
    expected: &[Option<Quantity>],
    context: &str,
) -> Result<()> {
    let deadline = Instant::now() + PEER_CONVERGENCE_TIMEOUT;
    let mut last_observed = Vec::new();
    loop {
        let mut matching = 0_usize;
        last_observed.clear();
        for (index, client) in clients.iter().enumerate() {
            match asset_quantities(client, asset_ids) {
                Ok(observed) if observed == expected => {
                    matching += 1;
                    last_observed.push(format!("peer {index}: {observed:?}"));
                }
                Ok(observed) => last_observed.push(format!(
                    "peer {index}: observed {observed:?}, expected {expected:?}"
                )),
                Err(error) => last_observed.push(format!("peer {index}: {error}")),
            }
        }
        if matching == clients.len() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(eyre!(
                "{context}: asset state did not converge within {PEER_CONVERGENCE_TIMEOUT:?}; {}",
                last_observed.join("; ")
            ));
        }
        sleep(POLL_INTERVAL).await;
    }
}
