//! Paid Kotodama calls against four independent validators, with certified outputs.

use super::{
    amount_args, asset_value, contract_state_values, deploy_threshold_escrow, open_escrow_args,
    sample_asset_definition_id, setup_ledger_for_sample, submit_contract_call_once,
    threshold_escrow_network, threshold_state_paths, trusted_call_intent,
    wait_for_tx_terminal_status,
};
use crate::contracts::{self, ExpectedCall, verify_contract_outcome_everywhere};
use eyre::{Result, ensure, eyre};
use integration_tests::sandbox::{self, SerializedNetwork};
use iroha_crypto::Hash;
use iroha_data_model::{
    Identifiable,
    asset::{AssetDefinitionId, AssetId},
    block::consensus::NexusFeeReceipt,
    isi::{Grant, SetParameter},
    nexus::FeeDebitSource,
    parameter::Parameter,
    query::asset::FindAssetDefinitionById,
    smart_contract::{ContractAddress, ContractAlias},
};
use iroha_primitives::numeric::{Numeric, Quantity};
use iroha_test_network::{NetworkPeer, PeerLifecycleEvent, read_on_dedicated_thread};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, CARPENTER_ID, load_sample_ivm};
use kotodama_lang::{
    session::{CompileRequest, CompilerSession},
    verify::VerificationOptions,
};
use norito::json::Value;

#[path = "replay.rs"]
mod replay;

const PROGRESS_SOURCE: &str = include_str!("drain.ko");

fn proved_driver() -> Result<Vec<u8>> {
    let report = CompilerSession::default()
        .verify(
            CompileRequest {
                source: PROGRESS_SOURCE,
                source_name: Some("drain.ko"),
            },
            &VerificationOptions {
                bytecode: true,
                require_coverage: true,
                ..Default::default()
            },
        )
        .map_err(|e| eyre!("{}", e.render_human()))?;
    ensure!(
        report.is_proved(),
        "driver verification failed: {:?}",
        report.to_json()
    );
    report
        .compared_artifact
        .ok_or_else(|| eyre!("missing compared driver artifact"))
}

#[test]
fn deployed_driver_uses_the_image_checked_for_progress() -> Result<()> {
    let artifact = proved_driver()?;
    let admitted = ivm::verify_contract_artifact(&artifact).map_err(|e| eyre!("{e}"))?;
    ensure!(admitted.contract_interface.entrypoints.len() == 2);
    Ok(())
}

/// Global fee buckets for the payer and configured sink, plus total issued supply.
#[derive(Debug, PartialEq, Eq)]
struct Money {
    payer: Quantity,
    sink: Quantity,
    supply: Quantity,
}

async fn money(network: &SerializedNetwork, asset: &AssetDefinitionId) -> Result<Money> {
    let mut first = None;
    for peer in network.validators() {
        let client = peer.client();
        let payer = asset_value(&client, &AssetId::new(asset.clone(), ALICE_ID.clone()))
            .await?
            .ok_or_else(|| eyre!("missing funded fee payer"))?;
        let sink = asset_value(&client, &AssetId::new(asset.clone(), BOB_ID.clone()))
            .await?
            .ok_or_else(|| eyre!("missing funded fee sink"))?;
        let id = asset.clone();
        let supply = read_on_dedicated_thread(move || -> Result<Quantity> {
            let definition = client
                .client()
                .query_single(FindAssetDefinitionById::new(id.clone()))?;
            ensure!(definition.id() == &id);
            Ok(definition.total_quantity().clone())
        })
        .await?;
        let current = Money {
            payer,
            sink,
            supply,
        };
        if let Some(previous) = &first {
            ensure!(
                previous == &current,
                "validators disagree on fee settlement"
            );
        }
        first = Some(current);
    }
    first.ok_or_else(|| eyre!("no validator supplied fee state"))
}

/// The sample closes permanently on either action. Run each on a fresh ledger.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Release,
    Refund,
}

impl Action {
    fn method(self) -> &'static str {
        match self {
            Self::Release => "release_if_ready",
            Self::Refund => "refund",
        }
    }

    fn principal(self) -> u32 {
        match self {
            Self::Release => 10,
            Self::Refund => 3,
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            Self::Release => "KOTODAMA",
            Self::Refund => "ESCROW_REFUND",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Initialized,
    Opened,
    Funded,
    Closed,
}

/// Keep the original certified charge across process replacement and Strict replay.
struct Paid {
    address: ContractAddress,
    height: u64,
    hash: Hash,
    expected: ExpectedCall,
    receipt: NexusFeeReceipt,
}

/// Each call is submitted once. Status supplies a height to investigate. The exact
/// certified output and every peer's ledger must independently agree at that height.
async fn paid_call(
    network: &SerializedNetwork,
    address: &ContractAddress,
    artifact: &[u8],
    method: &str,
    payload: Option<Value>,
    expected_call: ExpectedCall,
    trace: &str,
) -> Result<Paid> {
    let asset = iroha_config::parameters::defaults::nexus::fees::genesis_policy().fee_asset_id;
    let before = money(network, &asset).await?;
    let intent = trusted_call_intent(artifact, address, method, payload.as_ref())?;
    let client = network.validators()[0].client();
    let hash = submit_contract_call_once(
        &client,
        &ALICE_ID,
        ALICE_KEYPAIR.private_key(),
        &intent,
        payload.as_ref(),
        contracts::CONTRACT_STATE_PROBE_GAS_LIMIT,
        method,
    )
    .await?;
    let (kind, detail, height) = wait_for_tx_terminal_status(
        &client,
        &hex::encode(hash.as_ref()),
        network.sync_timeout(),
        method,
    )
    .await?;
    ensure!(
        kind == if matches!(expected_call, ExpectedCall::Applied) {
            "Applied"
        } else {
            "Rejected"
        },
        "{method}: {detail}"
    );
    let height = height.ok_or_else(|| eyre!("{method} lacks committed height: {detail}"))?;
    let receipt =
        verify_contract_outcome_everywhere(network, height, Some((hash.into(), expected_call)))
            .await?
            .ok_or_else(|| eyre!("{method} omitted the charged receipt"))?;
    let after = money(network, &asset).await?;
    let price: Quantity = "0.00005".parse()?;
    let metered = price.try_mul_decimal(&Numeric::from(receipt.schedule.gas_used))?;
    let expected = Quantity::one().checked_add(&metered)?;
    ensure!(
        receipt.fee_asset_id == asset
            && receipt.debit_source == FeeDebitSource::Account(ALICE_ID.clone())
            && receipt.schedule.gas_used > 0
            && receipt.schedule.base_fee == Quantity::one()
            && receipt.schedule.per_instruction_fee.is_zero()
            && receipt.schedule.per_byte_fee.is_zero()
            && receipt.schedule.per_gas_unit_fee == price
            && receipt.fee_amount == expected
            && before.payer.checked_sub(&after.payer)? == receipt.fee_amount
            && before.supply.checked_sub(&after.supply)? == receipt.fee_amount
            && before.sink == after.sink,
        "{method}: balance and supply do not match the metered charge"
    );
    eprintln!(
        "{trace}_SETTLED method={method} tx={hash} height={height} status={kind} validators=4 fee={expected} gas={}",
        receipt.schedule.gas_used
    );
    Ok(Paid {
        address: address.clone(),
        height,
        hash: hash.into(),
        expected: expected_call,
        receipt,
    })
}

async fn check_principal(network: &SerializedNetwork, expected: [u32; 3]) -> Result<()> {
    let id = sample_asset_definition_id();
    for peer in network.validators() {
        for (owner, amount) in [&*ALICE_ID, &*BOB_ID, &*CARPENTER_ID]
            .into_iter()
            .zip(expected)
        {
            let actual =
                asset_value(&peer.client(), &AssetId::new(id.clone(), owner.clone())).await?;
            ensure!(
                actual == (amount != 0).then(|| Quantity::from(amount)),
                "wrong principal balance for {owner}: {actual:?}, expected {amount}"
            );
        }
    }
    Ok(())
}

async fn deploy_driver(network: &SerializedNetwork, driver: &[u8]) -> Result<ContractAddress> {
    let client = network.validators()[0].client();
    let (drain, _, _, deployment) = read_on_dedicated_thread({
        let client = client.clone();
        let artifact = driver.to_vec();
        move || {
            contracts::deploy_contract_locally_signed_with_registration(
                &client,
                &artifact,
                ContractAlias::from_components("progress", None, "universal")?,
                false,
                Some(&ALICE_ID),
            )
        }
    })
    .await?;
    let height = contracts::wait_for_tx_applied(
        client.client(),
        deployment,
        network.sync_timeout(),
        "driver",
    )
    .await?;
    contracts::verify_contract_finality_everywhere(network, height, Some(deployment.into()))
        .await?;
    Ok(drain)
}

async fn exercise_progress(network: &SerializedNetwork) -> Result<()> {
    let driver = read_on_dedicated_thread(proved_driver).await?;
    // Independently identify the compiler and pricing assumptions of this
    // harness. The release runner compares them to the deploy compiler's proof.
    eprintln!(
        "KOTODAMA_PROFILE abi={} schedule={} policy={} transfer={} codec={} arguments={} utility={} return_bytes={} pricing={}",
        hex::encode(ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1)),
        ivm::gas::schedule_hash(),
        CompilerSession::default().policy_fingerprint(),
        ivm::gas::NATIVE_TRANSFER_GAS,
        ivm::gas::STATE_VALUE_CODEC_BASE,
        ivm::max_argument_record_gas(),
        ivm::value_utilities::BASE_GAS,
        ivm_abi::entrypoint::MAX_ENTRYPOINT_RETURN_RECORD_BYTES,
        ivm::gas::prepared::hash(),
    );
    eprintln!(
        "KOTODAMA_DRIVER image_hash={} gas_limit={}",
        iroha_crypto::Hash::new(&driver),
        contracts::CONTRACT_STATE_PROBE_GAS_LIMIT
    );
    let drain = deploy_driver(network, &driver).await?;
    let http = integration_tests::http::client();
    use ExpectedCall::{Applied, Rejected};
    for (method, rank, expected_call) in [
        ("hajimari", "2", Applied),
        ("tick", "1", Applied),
        ("tick", "0", Applied),
        (
            "tick",
            "0",
            Rejected {
                contract: "Drain",
                variant: "Empty",
                code: 1,
            },
        ),
    ] {
        paid_call(
            network,
            &drain,
            &driver,
            method,
            None,
            expected_call,
            Action::Release.prefix(),
        )
        .await?;
        for peer in network.validators() {
            let state = contract_state_values(&http, &peer.client(), &drain, &["pending"]).await?;
            ensure!(
                state["pending"].as_str() == Some(rank),
                "{method}: wrong rank {state:?}"
            );
        }
    }

    Ok(())
}

/// Compare all nine declared fields and each principal balance. The contract
/// retains `funded_amount_value` as history even after refunding that amount.
async fn check_escrow(
    network: &SerializedNetwork,
    address: &ContractAddress,
    action: Action,
    phase: Phase,
) -> Result<()> {
    let amount = action.principal();
    let balances = match (phase, action) {
        (Phase::Initialized | Phase::Opened, _) | (Phase::Closed, Action::Refund) => [20, 0, 0],
        (Phase::Funded, _) => [20 - amount, amount, 0],
        (Phase::Closed, Action::Release) => [20 - amount, 0, amount],
    };
    check_principal(network, balances).await?;
    let target = if phase == Phase::Initialized {
        "0"
    } else {
        "10"
    };
    let funded = if matches!(phase, Phase::Initialized | Phase::Opened) {
        0
    } else {
        amount
    };
    let closed = phase == Phase::Closed;
    let expected = [
        ("payer_account", Value::from(ALICE_ID.to_string())),
        ("recipient_account", Value::from(CARPENTER_ID.to_string())),
        ("escrow_account_id", Value::from(BOB_ID.to_string())),
        (
            "escrow_asset_definition",
            Value::from(sample_asset_definition_id().to_string()),
        ),
        ("target_amount_value", Value::from(target)),
        ("funded_amount_value", Value::from(funded.to_string())),
        (
            "is_open",
            Value::from(matches!(phase, Phase::Opened | Phase::Funded)),
        ),
        (
            "is_released",
            Value::from(closed && action == Action::Release),
        ),
        (
            "is_refunded",
            Value::from(closed && action == Action::Refund),
        ),
    ];
    let http = integration_tests::http::client();
    for peer in network.validators() {
        let state =
            contract_state_values(&http, &peer.client(), address, &threshold_state_paths()).await?;
        ensure!(
            state.len() == expected.len() && expected.iter().all(|(k, v)| state.get(*k) == Some(v)),
            "validator {} has unexpected escrow state: {state:?}",
            peer.mnemonic()
        );
    }
    Ok(())
}

/// Subscribe immediately before the intentional full stop. A process flag
/// alone cannot distinguish graceful termination from forced cleanup.
async fn stop_peers(network: &SerializedNetwork) -> Result<()> {
    use tokio::sync::broadcast::error::TryRecvError;
    let peers = network.all_peers().cloned().collect::<Vec<_>>();
    ensure!(network.validators().len() == 4 && peers.iter().all(NetworkPeer::is_running));
    let exits = peers.iter().map(NetworkPeer::events).collect::<Vec<_>>();
    network.shutdown().await;
    for (peer, mut events) in peers.iter().zip(exits) {
        ensure!(!peer.is_running() && peer.process_id().await.is_none());
        let mut terminated = false;
        loop {
            match events.try_recv() {
                Ok(PeerLifecycleEvent::Terminated { status }) => {
                    ensure!(
                        !terminated && status.success(),
                        "unexpected exit for {}: {status:?}",
                        peer.mnemonic()
                    );
                    terminated = true;
                }
                Ok(PeerLifecycleEvent::Killed | PeerLifecycleEvent::Spawned) => {
                    return Err(eyre!(
                        "forced termination or replacement of {}",
                        peer.mnemonic()
                    ));
                }
                Ok(_) => {}
                Err(TryRecvError::Lagged(_)) => return Err(eyre!("lost validator exit evidence")),
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        ensure!(terminated, "missing exit for {}", peer.mnemonic());
    }
    Ok(())
}

async fn recover(
    network: &SerializedNetwork,
    address: &ContractAddress,
    action: Action,
    phase: Phase,
    payments: &[Paid],
) -> Result<()> {
    let last = payments
        .last()
        .ok_or_else(|| eyre!("empty recovery prefix"))?;
    let fee = iroha_config::parameters::defaults::nexus::fees::genesis_policy().fee_asset_id;
    let before = money(network, &fee).await?;
    stop_peers(network).await?;
    for peer in network.validators() {
        let layers: Vec<_> = network.config_layers_for_peer(peer).collect();
        tokio::time::timeout(
            network.peer_startup_timeout(),
            peer.start_checked(layers.iter(), None),
        )
        .await
        .map_err(|_| eyre!("escrow restart exceeded startup timeout"))??;
    }
    // Durable block count alone does not imply applied recovery. The verifier
    // waits for applied height before checking the genesis-anchored proofs.
    for call in payments.iter().rev() {
        let receipt = verify_contract_outcome_everywhere(
            network,
            call.height,
            Some((call.hash, call.expected)),
        )
        .await?;
        ensure!(
            receipt.as_ref() == Some(&call.receipt),
            "receipt changed after restart"
        );
    }
    ensure!(
        money(network, &fee).await? == before,
        "restart changed payer, sink or supply"
    );
    check_escrow(network, address, action, phase).await?;
    eprintln!(
        "ESCROW_RESTART method={} genesis={} tx={} height={} validators=4 exits=4",
        action.method(),
        Hash::from(network.genesis().0.hash()),
        last.hash,
        last.height
    );
    Ok(())
}

async fn exercise(network: &SerializedNetwork, action: Action) -> Result<()> {
    if action == Action::Release {
        Box::pin(exercise_progress(network)).await?;
    }
    let client = network.validators()[0].client();
    setup_ledger_for_sample(&client, &sample_asset_definition_id(), 20).await?;
    let (escrow, constructor) = deploy_threshold_escrow(&client).await?;
    let artifact = load_sample_ivm("threshold_escrow");
    let pinned: &[u8] = include_bytes!("../../fixtures/ivm/threshold_escrow.to");
    ensure!(
        artifact.as_ref() == pinned,
        "Cargo staged a different escrow image"
    );
    // The status snapshot can lag and durable storage can lead application.
    // Authenticate this constructor on every validator before reading balances.
    let mut final_height = constructor
        .height
        .ok_or_else(|| eyre!("escrow constructor lacks committed height"))?;
    contracts::verify_contract_finality_everywhere(
        network,
        final_height,
        Some(constructor.hash.into()),
    )
    .await?;
    check_escrow(network, &escrow, action, Phase::Initialized).await?;
    let mut payments = Vec::with_capacity(3);
    use ExpectedCall::{Applied, Rejected};
    for (method, payload, expected_call, phase) in [
        (
            "open_escrow",
            Some(open_escrow_args(10)),
            Applied,
            Phase::Opened,
        ),
        (
            "deposit",
            Some(amount_args(u64::from(action.principal()))),
            Applied,
            Phase::Funded,
        ),
        (action.method(), None, Applied, Phase::Closed),
        (
            action.method(),
            None,
            Rejected {
                contract: "ThresholdEscrow",
                variant: "NotOpen",
                code: 4,
            },
            Phase::Closed,
        ),
    ] {
        let call = paid_call(
            network,
            &escrow,
            artifact.as_ref(),
            method,
            payload,
            expected_call,
            action.prefix(),
        )
        .await?;
        ensure!(
            call.height > final_height,
            "settlement height did not advance"
        );
        final_height = call.height;
        check_escrow(network, &escrow, action, phase).await?;
        if phase != Phase::Opened {
            payments.push(call);
        }
        if phase == Phase::Funded || matches!(expected_call, Rejected { .. }) {
            Box::pin(recover(network, &escrow, action, phase, &payments)).await?;
        }
    }
    let payments = payments
        .try_into()
        .map_err(|_| eyre!("expected deposit, closure and charged duplicate"))?;
    stop_peers(network).await?;
    replay::verify_payments(network, payments, artifact.as_ref(), action).await
}

#[test]
fn paid_progress_and_escrow_settle_on_four_validators() -> Result<()> {
    super::run_escrow_test(
        stringify!(paid_progress_and_escrow_settle_on_four_validators),
        run_paid_progress_and_escrow,
    )
}

async fn run_paid_progress_and_escrow(context: &str) -> Result<()> {
    Box::pin(run_paid_fixture(context, Action::Release)).await?;
    Box::pin(run_paid_fixture(
        &format!("{context}::refund"),
        Action::Refund,
    ))
    .await
}

fn paid_builder(action: Action) -> Result<iroha_test_network::NetworkBuilder> {
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    ensure!(fees.fee_asset_id != sample_asset_definition_id());
    fees.fee_sink_account_id = BOB_ID.clone();
    fees.base_fee = Quantity::one();
    fees.per_instruction_fee = Quantity::zero();
    fees.per_byte_fee = Quantity::zero();
    fees.per_gas_unit_fee = "0.00005".parse()?;
    let builder = threshold_escrow_network()
        .with_peers(4)
        .with_permissioned_consensus()
        .with_auto_populated_trusted_peers()
        .with_config_layer(|layer| {
            layer.write(["nexus", "storage", "local_budget_bytes"], 1_i64 << 30);
            // Same handshake work envelope as the native finality restart fixture.
            // Keep PoW enabled at normal difficulty on this local full mesh.
            for (key, amount) in [
                (
                    "memory_kib",
                    i64::from(iroha_crypto::soranet::puzzle::MIN_MEMORY_KIB),
                ),
                ("time_cost", 1),
                ("lanes", 1),
            ] {
                layer.write(
                    ["network", "soranet_handshake", "pow", "puzzle", key],
                    amount,
                );
            }
        })
        .with_genesis_instruction(SetParameter::new(
            contracts::contract_probe_block_gas_parameter(),
        ))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            fees.into_custom_parameter()
                .map_err(|error| eyre!("paid genesis: {error}"))?,
        )));
    // Only the release fixture deploys Drain. Distinct signed genesis
    // instructions also distinguish the two histories under a fixed test seed.
    let builder = match action {
        Action::Release => builder.with_genesis_instruction(Grant::account_permission(
            contracts::contract_alias_management_permission("progress"),
            ALICE_ID.clone(),
        )),
        Action::Refund => builder,
    };
    Ok(builder)
}

async fn run_paid_fixture(context: &str, action: Action) -> Result<()> {
    let network = sandbox::start_network_async_or_skip(paid_builder(action)?, context).await?;
    let network = sandbox::enforce_network_start_requirement(network, context)?
        .ok_or_else(|| eyre!("required paid network unavailable: {context}"))?;
    ensure!(network.validators().len() == 4 && network.all_peers().count() == 4);
    let result = Box::pin(exercise(&network, action)).await;
    network.shutdown_and_release().await;
    result
}
