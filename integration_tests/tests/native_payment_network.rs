//! Four real validators deliver and recover a paid native receipt at the final block.

use std::{num::NonZeroU64, sync::Arc, time::Duration};

use eyre::{Result, WrapErr, ensure, eyre};
use integration_tests::sandbox;
use iroha::{
    client::{
        FileNativePaymentFinality, MAX_NATIVE_PAYMENT_FINALITY_BYTES, NativePaymentRequest,
        NativePaymentRunOptions, PaymentCreditStatus, PaymentInbox,
    },
    collections::{Collection, ListQuery},
    workflow::{FileWorkflowStorage, WorkflowRunOptions},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::{Account, AccountId},
    asset::{AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
    block::consensus::NexusFeeSettlementV1,
    domain::Domain,
    isi::{
        AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements, Mint,
        Register, SettleAtomic, SettlementId,
    },
    nexus::FeeDebitSource,
    parameter::system::ConsensusMode,
    query::asset::{FindAssetById, FindAssetDefinitionById},
    sumeragi_finality::{
        SignedGenesisPinsV1, SumeragiFinalityVerifier, authenticate_signed_genesis_v1,
    },
    transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent},
};
use iroha_model_base::{domain::DomainId, metadata::Metadata, name::Name};
use iroha_primitives::numeric::Quantity;
use iroha_test_network::{Network, NetworkBuilder};
use iroha_test_samples::ALICE_ID;
use sha2::{Digest as _, Sha256};

use crate::status_poll;

#[path = "native_payment_network/allowance.rs"]
mod allowance;
#[path = "native_payment_network/concurrent_gateways.rs"]
mod concurrent_gateways;
#[path = "native_payment_network/full_return.rs"]
mod full_return;
#[path = "support/paid_notification.rs"]
mod notification;
#[path = "native_payment_network/push.rs"]
mod push;
#[path = "native_payment_network/rejected_payment.rs"]
mod rejected_payment;
#[cfg(unix)]
#[path = "native_payment_network/resource_bound.rs"]
mod resource_bound;
#[path = "support/retained_state.rs"]
mod retained_state;
#[path = "native_payment_network/transfer_throughput.rs"]
mod transfer_throughput;

/// Independently reconstruct a common certified cut from one closed validator.
fn replay_stopped(network: &Network, height: u64) -> Result<Arc<iroha_core::state::State>> {
    let peer = &network.validators()[0];
    ensure!(!peer.is_running());
    let (config, sora) = peer
        .latest_start_config()
        .ok_or_else(|| eyre!("missing original payment run configuration"))?;
    ensure!(!sora, "unexpected profile for permissioned payment fixture");
    let voters = network.validators().iter().map(|peer| peer.id()).collect();
    retained_state::replay(
        &config,
        &peer.kura_store_dir(),
        &network.genesis(),
        &network.chain_id(),
        &voters,
        height,
    )
}

/// Successfully consume every collection page before treating an absent balance as zero.
pub(super) fn account_snapshot(
    client: &iroha::blocking::Client,
    owner: &AccountId,
) -> Result<std::collections::BTreeMap<AssetId, Quantity>> {
    // A one-row page exercises cursor traversal for every funded payer in these tests.
    let mut rows = client.list(
        Collection::AccountAssets(owner.clone()),
        ListQuery::new().limit(1).include_total(),
    );
    let mut balances = std::collections::BTreeMap::new();
    for row in rows.by_ref() {
        let row = row?;
        ensure!(
            row.get("account_id").and_then(norito::json::Value::as_str)
                == Some(owner.to_string().as_str())
        );
        ensure!(row.get("scope").and_then(norito::json::Value::as_str) == Some("global"));
        let definition = row
            .get("asset")
            .and_then(norito::json::Value::as_str)
            .ok_or_else(|| eyre!("account asset row has no canonical asset definition"))?
            .parse::<AssetDefinitionId>()?;
        let quantity = row
            .get("quantity")
            .and_then(norito::json::Value::as_str)
            .ok_or_else(|| eyre!("account asset row has no quantity"))?
            .parse::<Quantity>()?;
        ensure!(
            balances
                .insert(AssetId::of(definition, owner.clone()), quantity)
                .is_none(),
            "duplicate asset in complete account snapshot"
        );
    }
    ensure!(
        rows.total() == Some(u64::try_from(balances.len())?),
        "account asset pages did not cover the reported total"
    );
    Ok(balances)
}

/// Open one payment's bounded custody with an explicit test-only key, retained on restart.
fn payment_finality(
    directory: impl AsRef<std::path::Path>,
) -> Result<Arc<FileNativePaymentFinality>> {
    Ok(Arc::new(FileNativePaymentFinality::open(
        directory,
        &[0x78; 32],
        MAX_NATIVE_PAYMENT_FINALITY_BYTES,
    )?))
}

fn key(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
}

fn principal() -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(
        DomainId::try_new("nativepayment", "universal").unwrap(),
        "principal".parse().unwrap(),
    )
}

fn fee_asset() -> AssetDefinitionId {
    AssetDefinitionId::parse_address_literal(
        &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
    )
    .unwrap()
}

const NATIVE_PAYMENT_STORAGE_BYTES: i64 = 1 << 30;

fn builder(payer: &AccountId, recipient: &AccountId) -> NetworkBuilder {
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.fee_asset_id = fee_asset();
    fees.fee_sink_account_id = ALICE_ID.clone();
    fees.base_fee = 1_u32.into();
    fees.per_byte_fee = 0_u32.into();
    fees.per_instruction_fee = 0_u32.into();
    fees.per_gas_unit_fee = 0_u32.into();
    NetworkBuilder::new()
        .with_peers(4)
        .with_permissioned_consensus()
        .with_auto_populated_trusted_peers()
        .with_base_seed("native-payment-final-tip-v1")
        .with_genesis_keypair(key(0x75))
        .with_config_layer(|layer| {
            layer.write(
                ["nexus", "storage", "local_budget_bytes"],
                NATIVE_PAYMENT_STORAGE_BYTES,
            );
        })
        .with_genesis_instruction(iroha_data_model::isi::SetParameter::new(
            iroha_data_model::parameter::Parameter::Custom(fees.into_custom_parameter().unwrap()),
        ))
        // The payer has its own account read authority, with no ledger-wide read grant.
        .with_genesis_instruction(Register::account(Account::new(payer.clone())))
        .with_genesis_instruction(Register::account(Account::new(recipient.clone())))
        .with_genesis_instruction(Register::domain(Domain::new(
            DomainId::try_new("nativepayment", "universal").unwrap(),
        )))
        .with_genesis_instruction(Register::asset_definition(AssetDefinition::numeric(
            principal(),
            "Payment principal",
            AssetBalancePolicy::Global,
            None,
        )))
        .with_genesis_instruction(Mint::asset_quantity(
            1_000_000_u32,
            AssetId::of(principal(), payer.clone()),
        ))
        .with_genesis_instruction(Register::asset_definition(AssetDefinition::numeric(
            fee_asset(),
            "Canonical payment fee asset",
            AssetBalancePolicy::Global,
            None,
        )))
        .with_genesis_instruction(Mint::asset_quantity(
            100_u32,
            AssetId::of(fee_asset(), payer.clone()),
        ))
        .with_genesis_instruction(Mint::asset_quantity(
            100_u32,
            AssetId::of(fee_asset(), ALICE_ID.clone()),
        ))
}

fn pins(network: &Network) -> Result<(Vec<u8>, SignedGenesisPinsV1)> {
    let genesis = network.genesis().0;
    let wire = genesis.encode_wire()?;
    let mut roster: Vec<_> = network
        .topology_entries()
        .iter()
        .map(|entry| entry.peer.clone())
        .collect();
    roster.sort();
    let pins = SignedGenesisPinsV1 {
        chain_id: network.chain_id().to_string(),
        network_id: network.network_id(),
        genesis_hash: genesis.hash(),
        signed_genesis_sha256: Sha256::digest(&wire).into(),
        genesis_public_key: key(0x75).public_key().clone(),
        roster,
        mode: ConsensusMode::Permissioned,
    };
    Ok((wire, pins))
}

async fn wait_for_applied_height(network: &Network, height: u64) -> Result<()> {
    // Kura can already contain this height while startup replay has not published State.
    // The live status owner reports its classified committed State height. Readiness here
    // never submits a transaction or needs a successor to the original payment.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        let mut ready = true;
        for (index, peer) in network.validators().iter().enumerate() {
            let status = status_poll::read_until(deadline, || peer.status())
                .await
                .wrap_err_with(|| format!("validator {index} awaiting applied height {height}"))?;
            ready &= status.blocks >= height;
        }
        if ready {
            return Ok(());
        }
        let wake = tokio::time::Instant::now() + Duration::from_millis(200);
        tokio::time::sleep_until(wake.min(deadline)).await;
    }
}

fn verifier(wire: &[u8], pins: &SignedGenesisPinsV1) -> Result<SumeragiFinalityVerifier> {
    let authenticated = authenticate_signed_genesis_v1(wire, pins)?;
    Ok(SumeragiFinalityVerifier::new(
        authenticated.block(),
        &pins.chain_id,
        authenticated.validators().to_vec(),
    )?)
}

#[test]
fn native_payment_genesis_authenticates_exact_preexecuted_signed_root() -> Result<()> {
    let payer = AccountId::new(key(0x76).public_key().clone());
    let recipient = AccountId::new(key(0x77).public_key().clone());
    let network = builder(&payer, &recipient).build();
    let genesis = network.genesis().0;
    ensure!(genesis.has_results());
    ensure!(genesis.commit_certificate().is_none());
    let (wire, selected) = pins(&network)?;
    ensure!(selected.genesis_hash == genesis.hash());
    ensure!(selected.network_id == iroha_data_model::NetworkId::from_genesis_hash(genesis.hash()));
    let authenticated = authenticate_signed_genesis_v1(&wire, &selected)?;
    ensure!(authenticated.block().encode_wire()? == wire);
    ensure!(authenticated.block().hash() == selected.genesis_hash);
    ensure!(authenticated.epoch().network_id == selected.network_id);
    verifier(&wire, &selected)?;
    Ok(())
}

#[test]
fn paid_payment_and_bank_credit_resume_after_all_validators_restart_at_final_tip() -> Result<()> {
    paid_payment_at_final_tip(
        stringify!(paid_payment_and_bank_credit_resume_after_all_validators_restart_at_final_tip),
        None,
    )
}

#[test]
fn controller_rotation_preserves_one_paid_effect_at_restart() -> Result<()> {
    paid_payment_at_final_tip(
        stringify!(controller_rotation_preserves_one_paid_effect_at_restart),
        Some(key(0x79)),
    )
}

fn paid_payment_at_final_tip(label: &str, previous_controller: Option<KeyPair>) -> Result<()> {
    use iroha::client::NativePaymentError;
    use iroha_data_model::{
        account::AccountController,
        isi::{Grant, ReplaceAccountController},
    };
    use iroha_executor_data_model::permission::account::CanReplaceAccountController;

    let payer = AccountId::new(key(0x76).public_key().clone());
    let recipient = AccountId::new(key(0x77).public_key().clone());
    let genesis = if let Some(controller) = &previous_controller {
        // The recipient may replace only this controller. Their single fee unit
        // covers the rekey, keeping the payer's full balance available at H2.
        let account = AccountId::new(controller.public_key().clone());
        builder(&account, &recipient)
            .with_genesis_instruction(Grant::account_permission(
                CanReplaceAccountController { account },
                recipient.clone(),
            ))
            .with_genesis_instruction(Mint::asset_quantity(
                1_u32,
                AssetId::of(fee_asset(), recipient.clone()),
            ))
    } else {
        builder(&payer, &recipient)
    };
    // The fixed-height push fixture observes the first post-genesis payment.
    // The controller replacement case has a separate transaction at that height.
    let (genesis, listener) = if previous_controller.is_none() {
        let (recipe, listener) = notification::configure(genesis)?;
        (
            recipe.with_config_layer(|layer| {
                layer.write(["torii", "push", "request_timeout_ms"], 300_000_i64);
            }),
            Some(listener),
        )
    } else {
        (genesis, None)
    };
    let (network, rt) =
        sandbox::start_network_blocking_or_skip(genesis, label)?.ok_or_else(|| {
            eyre!("required four-process native payment acceptance cannot skip startup")
        })?;
    let result = (|| -> Result<()> {
        ensure!(network.validators().len() == 4 && network.topology_entries().len() == 4);
        let original_pids = rt.block_on(async {
            let mut pids = Vec::new();
            for peer in network.validators() {
                pids.push(
                    peer.process_id()
                        .await
                        .ok_or_else(|| eyre!("validator is not a live process"))?,
                );
            }
            Ok::<_, eyre::Report>(pids)
        })?;
        let (genesis_wire, selected_pins) = pins(&network)?;
        let gateway = network.validators()[0].client_for(&payer, key(0x76).private_key().clone());
        let genesis_height = status_poll::read_client(&rt, &gateway)?.blocks;
        ensure!(genesis_height == 1);
        let device = if let Some(listener) = listener {
            let root = notification::register(
                &network.validators()[2],
                &rt,
                &network.genesis().0.header(),
                std::time::Instant::now() + Duration::from_secs(60),
                &recipient,
                &key(0x77),
            )?;
            let listener = rt.block_on(async { tokio::net::TcpListener::from_std(listener) })?;
            Some((root, listener))
        } else {
            None
        };
        let fee_intent = FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                fee_asset(),
                Quantity::one(),
            )],
            None,
        );
        let invoice = |owner: &AccountId| -> Result<NativePaymentRequest> {
            Ok(NativePaymentRequest::new(
                SettleAtomic::new(
                    network.network_id(),
                    SettlementId::new(owner.clone(), "invoice-250000".parse()?),
                    AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
                        source: AssetId::of(principal(), owner.clone()),
                        recipient: recipient.clone(),
                        quantity: 250_000_u32.into(),
                    }])
                    .map_err(|error| eyre!(error))?,
                    AtomicSettlementEscrows::empty(),
                    NonZeroU64::new(genesis_height + 100).unwrap(),
                    Metadata::default(),
                ),
                fee_intent.clone(),
            )?)
        };
        // Keep application custody with peer stores when KEEP_DIRS preserves this network.
        let root = tempfile::tempdir_in(network.env_dir())?.keep();
        let request = invoice(&payer)?;
        let rotation = if let Some(controller) = previous_controller {
            let previous = AccountId::new(controller.public_key().clone());
            let stale = invoice(&previous)?;
            let former =
                network.validators()[0].client_for(&previous, controller.private_key().clone());
            let original_id = former.account_client().native_payment_workflow_id(&stale)?;
            let manager =
                network.validators()[2].client_for(&recipient, key(0x77).private_key().clone());
            let transaction = manager.submit(
                ReplaceAccountController {
                    account: previous.clone(),
                    new_controller: AccountController::single(key(0x76).public_key().clone()),
                },
                fee_intent.clone(),
            )?;
            rt.block_on(wait_for_applied_height(&network, 2))?;
            // A new controller must authorize a fresh payer-scoped intent. The
            // old request stays bound to its original account and journal ID.
            ensure!(matches!(
                gateway.account_client().native_payment(
                    stale,
                    Arc::new(FileWorkflowStorage::open_or_create(root.join("payer"))?),
                    payment_finality(root.join("payer-finality"))?,
                    verifier(&genesis_wire, &selected_pins)?,
                ),
                Err(NativePaymentError::InvalidRequest(_))
            ));
            ensure!(
                gateway
                    .account_client()
                    .native_payment_workflow_id(&request)?
                    != original_id
            );
            Some(allowance::Rotation {
                previous,
                transaction,
            })
        } else {
            None
        };
        let initial_height = if rotation.is_some() {
            let height = rt.block_on(gateway.client().status().get())?.blocks;
            ensure!(height == 2);
            height
        } else {
            genesis_height
        };
        let options = NativePaymentRunOptions {
            workflow: WorkflowRunOptions {
                observation_timeout: Duration::from_secs(120),
                poll_interval: Duration::from_millis(200),
                ..WorkflowRunOptions::default()
            },
            ..NativePaymentRunOptions::default()
        };
        let operation = gateway.account_client().native_payment(
            request.clone(),
            Arc::new(FileWorkflowStorage::open_or_create(root.join("payer"))?),
            payment_finality(root.join("payer-finality"))?,
            verifier(&genesis_wire, &selected_pins)?,
        )?;
        let settled = rt.block_on(operation.submit(&options))?;
        let final_height = settled.receipt.settlement().block_height;
        ensure!(
            final_height == initial_height + 1,
            "only the payment may advance the chain"
        );
        let fee = settled
            .receipt
            .nexus_fee_receipt()
            .ok_or_else(|| eyre!("missing authenticated fee"))?;
        ensure!(fee.fee_amount == Quantity::one());
        ensure!(fee.settlement == NexusFeeSettlementV1::Burn);
        ensure!(fee.debit_source == FeeDebitSource::Account(payer.clone()));
        ensure!(fee.fee_asset_id == fee_asset());
        rt.block_on(network.ensure_blocks(final_height))?;
        rt.block_on(wait_for_applied_height(&network, final_height))?;
        let live_context = rt.block_on(allowance::audit(
            &network,
            allowance::Phase::BeforeRestart,
            allowance::Expected::Payment {
                original: &settled.receipt,
                rotation: rotation.as_ref(),
            },
        ))?;
        ensure!(live_context == settled.receipt.context_id());
        let delivery = if let Some((push_root, listener)) = device {
            let mut provider =
                push::Provider::new(&network, push_root, listener, &recipient, &settled.receipt)?;
            let unacknowledged = rt.block_on(provider.accept_payment())?;
            Some((provider, unacknowledged))
        } else {
            None
        };
        let original_hash = settled.receipt.transaction_hash();
        let original_settlement = settled.receipt.settlement().clone();
        let destination = AssetId::of(principal(), recipient.clone());
        let customer: Name = "customer-one".parse()?;
        let inbox = PaymentInbox::new(Arc::new(FileWorkflowStorage::open_or_create(
            root.join("bank"),
        )?))?;
        ensure!(
            inbox.credit(&settled.receipt, &customer, &destination)?
                == PaymentCreditStatus::Recorded
        );
        ensure!(
            inbox
                .pending_notification(&settled.receipt, &customer, &destination)?
                .is_some()
        );
        drop(inbox);
        drop(settled);
        drop(operation);
        drop(gateway);

        // Persisted completion and inbox bytes grant no verification status. Stop every node,
        // replay the same stores, and refetch the original proof through a different gateway.
        rt.block_on(network.shutdown());
        let delivery = if let Some((provider, unacknowledged)) = delivery {
            drop(unacknowledged);
            let pending = provider.stopped(&network)?;
            Some((provider, pending))
        } else {
            None
        };
        // Exercise the same Strict replay as the maximum-size case on the
        // ordinary test stack, independently of the maximum transport budget.
        {
            use iroha_core::state::{StorageReadOnly as _, WorldReadOnly as _};

            let state = replay_stopped(&network, final_height)?;
            let view = state.try_view_once()?;
            if let Some(rotation) = &rotation {
                ensure!(view.world().accounts().get(&rotation.previous).is_none());
                ensure!(view.world().accounts().get(&payer).is_some());
            }
            let receipts = view.world().settlement_receipts();
            ensure!(receipts.iter().count() == 1);
            ensure!(
                receipts.get(&request.intent().settlement_id) == Some(&original_settlement),
                "cold replay changed the authenticated payment receipt"
            );
        }
        rt.block_on(network.restart_with_first_validator_layer(&Default::default()))?;
        rt.block_on(network.ensure_blocks(final_height))?;
        rt.block_on(wait_for_applied_height(&network, final_height))?;
        rt.block_on(async {
            for (peer, original_pid) in network.validators().iter().zip(&original_pids) {
                ensure!(
                    peer.process_id()
                        .await
                        .is_some_and(|pid| pid != *original_pid)
                );
            }
            Ok::<_, eyre::Report>(())
        })?;
        let resumed_gateway =
            network.validators()[1].client_for(&payer, key(0x76).private_key().clone());
        let resumed = resumed_gateway.account_client().native_payment(
            request.clone(),
            Arc::new(FileWorkflowStorage::open_or_create(root.join("payer"))?),
            payment_finality(root.join("payer-finality"))?,
            verifier(&genesis_wire, &selected_pins)?,
        )?;
        let recovered = rt
            .block_on(resumed.recover(&options))?
            .receipt
            .ok_or_else(|| eyre!("final-tip payment was not recovered"))?;
        ensure!(
            recovered.transaction_hash() == original_hash
                && recovered.settlement() == &original_settlement
                && recovered.context_id() == live_context
        );
        ensure!(
            live_context
                == rt.block_on(allowance::audit(
                    &network,
                    allowance::Phase::AfterRestart,
                    allowance::Expected::Payment {
                        original: &recovered,
                        rotation: rotation.as_ref(),
                    }
                ))?
        );
        if let Some((provider, pending)) = delivery {
            provider.acknowledge(&rt, &pending, &recipient, &recovered)?;
        }
        let inbox = PaymentInbox::new(Arc::new(FileWorkflowStorage::open_or_create(
            root.join("bank"),
        )?))?;
        ensure!(
            inbox.credit(&recovered, &customer, &destination)?
                == PaymentCreditStatus::AlreadyRecorded {
                    notification_pending: true
                }
        );
        inbox.acknowledge_notification(&recovered, &customer, &destination)?;
        inbox.acknowledge_notification(&recovered, &customer, &destination)?;
        ensure!(
            inbox
                .pending_notification(&recovered, &customer, &destination)?
                .is_none()
        );

        // A second gateway has no local payment journal. Consensus identity locates the
        // original successful carrier before it can sign or charge another transaction.
        let second_gateway = resumed_gateway.account_client().native_payment(
            request,
            Arc::new(FileWorkflowStorage::open_or_create(
                root.join("second-gateway"),
            )?),
            payment_finality(root.join("second-gateway-finality"))?,
            verifier(&genesis_wire, &selected_pins)?,
        )?;
        let repeated = rt.block_on(second_gateway.resume(&options))?;
        ensure!(repeated.receipt.transaction_hash() == original_hash);
        ensure!(
            inbox.credit(&repeated.receipt, &customer, &destination)?
                == PaymentCreditStatus::AlreadyRecorded {
                    notification_pending: false
                }
        );
        for peer in network.validators() {
            let client = peer.client();
            ensure!(
                status_poll::read_client(&rt, &client)?.blocks == final_height,
                "receipt delivery or recovery produced unrelated traffic"
            );
            let payer_asset = client
                .client()
                .query_single(FindAssetById::new(AssetId::of(principal(), payer.clone())))?;
            let recipient_asset = client
                .client()
                .query_single(FindAssetById::new(destination.clone()))?;
            let payer_fees = client
                .client()
                .query_single(FindAssetById::new(AssetId::of(fee_asset(), payer.clone())))?;
            let sink_fees = client
                .client()
                .query_single(FindAssetById::new(AssetId::of(
                    fee_asset(),
                    ALICE_ID.clone(),
                )))?;
            ensure!(payer_asset.value() == &Quantity::from(750_000_u32));
            ensure!(recipient_asset.value() == &Quantity::from(250_000_u32));
            ensure!(payer_fees.value() == &Quantity::from(99_u32));
            ensure!(
                sink_fees.value() == &Quantity::from(100_u32),
                "Nexus burns its one paid fee; the configured sink must retain its genesis 100, got {}",
                sink_fees.value()
            );
            let fee_definition = client
                .client()
                .query_single(FindAssetDefinitionById::new(fee_asset()))?;
            ensure!(
                fee_definition.total_quantity() == &Quantity::from(199_u32),
                "the payment's one Nexus fee must burn supply from 200, got {}",
                fee_definition.total_quantity()
            );
        }
        Ok(())
    })();
    rt.block_on(network.shutdown_and_release());
    result
}
