//! Paid Kotodama calls against four independent validators, with certified outputs.

use super::{
    amount_args, asset_value, contract_state_values, deploy_threshold_escrow, open_escrow_args,
    sample_asset_definition_id, setup_ledger_for_sample, submit_contract_call_once,
    threshold_escrow_network, trusted_call_intent, wait_for_tx_terminal_status,
};
use crate::contracts::{self, ExpectedCall, verify_contract_outcome_everywhere};
use eyre::{Result, ensure, eyre};
use integration_tests::sandbox::{self, SerializedNetwork};
use iroha_data_model::{
    Identifiable,
    asset::{AssetDefinitionId, AssetId},
    isi::{Grant, SetParameter},
    nexus::FeeDebitSource,
    parameter::Parameter,
    query::asset::FindAssetDefinitionById,
    smart_contract::{ContractAddress, ContractAlias},
};
use iroha_primitives::numeric::{Numeric, Quantity};
use iroha_test_network::read_on_dedicated_thread;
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
#[derive(Debug, PartialEq)]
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

/// Each call is submitted once. Status supplies a height to investigate. The exact
/// certified output and every peer's ledger must independently agree at that height.
async fn paid_call(
    network: &SerializedNetwork,
    address: &ContractAddress,
    artifact: &[u8],
    method: &str,
    payload: Option<Value>,
    expected_call: ExpectedCall,
) -> Result<(u64, iroha_crypto::Hash)> {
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
        "KOTODAMA_SETTLED method={method} tx={hash} height={height} status={kind} validators=4 fee={expected} gas={}",
        receipt.schedule.gas_used
    );
    Ok((height, hash.into()))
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

async fn exercise(network: &SerializedNetwork) -> Result<()> {
    let client = network.validators()[0].client();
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
    let (drain, _, _, deployment) = read_on_dedicated_thread({
        let client = client.clone();
        let artifact = driver.clone();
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
        paid_call(network, &drain, &driver, method, None, expected_call).await?;
        for peer in network.validators() {
            let state = contract_state_values(&http, &peer.client(), &drain, &["pending"]).await?;
            ensure!(
                state["pending"].as_str() == Some(rank),
                "{method}: wrong rank {state:?}"
            );
        }
    }

    setup_ledger_for_sample(&client, &sample_asset_definition_id(), 20).await?;
    let escrow = deploy_threshold_escrow(&client).await?;
    let artifact = load_sample_ivm("threshold_escrow");
    // The setup helper returns after local application. Establish a common
    // starting cut before measuring any balance differences.
    let status = read_on_dedicated_thread(move || -> Result<_> {
        Ok(client.client().get_sumeragi_status()?.applied_height)
    })
    .await?;
    network.ensure_blocks(status).await?;
    check_principal(network, [20, 0, 0]).await?;
    let mut payments = Vec::new();
    let mut final_height = status;
    for (method, payload, expected_call, expected) in [
        (
            "open_escrow",
            Some(open_escrow_args(10)),
            Applied,
            [20, 0, 0],
        ),
        ("deposit", Some(amount_args(10)), Applied, [10, 10, 0]),
        ("release_if_ready", None, Applied, [10, 0, 10]),
        (
            "release_if_ready",
            None,
            Rejected {
                contract: "ThresholdEscrow",
                variant: "NotOpen",
                code: 4,
            },
            [10, 0, 10],
        ),
    ] {
        let (height, hash) = paid_call(
            network,
            &escrow,
            artifact.as_ref(),
            method,
            payload,
            expected_call,
        )
        .await?;
        ensure!(height > final_height, "settlement height did not advance");
        final_height = height;
        if matches!(method, "deposit" | "release_if_ready") {
            payments.push((height, hash));
        }
        check_principal(network, expected).await?;
    }
    let payments = payments
        .try_into()
        .map_err(|_| eyre!("expected deposit, release and rejected second release"))?;
    network.shutdown().await;
    replay::verify_payments(network, payments, artifact.as_ref()).await
}

#[tokio::test]
async fn paid_progress_and_escrow_settle_on_four_validators() -> Result<()> {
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
        )))
        .with_genesis_instruction(Grant::account_permission(
            contracts::contract_alias_management_permission("progress"),
            ALICE_ID.clone(),
        ));
    let context = stringify!(paid_progress_and_escrow_settle_on_four_validators);
    let network = sandbox::start_network_async_or_skip(builder, context).await?;
    let Some(network) = sandbox::enforce_network_start_requirement(network, context)? else {
        return Ok(());
    };
    ensure!(network.validators().len() == 4 && network.all_peers().count() == 4);
    let result = Box::pin(exercise(&network)).await;
    network.shutdown_and_release().await;
    result
}
