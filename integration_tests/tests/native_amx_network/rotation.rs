//! Real 4→7→4 committee custody with one original fee-blocked AMX decision.
//!
//! This separate workload test intentionally performs real customer payments and
//! committee ceremonies. The two no-successor tests own idle-finality acceptance.

use super::*;
use crate::amx_harness as amx;
use evidence::PendingKind;
use iroha_config::base::toml::WriteExt as _;
use iroha_data_model::{
    asset::AssetBalanceScope,
    parameter::{CustomParameter, system::ConsensusMode},
    sumeragi_amx::AmxOutcomeV1,
};
use iroha_model_base::domain::DomainId;

#[path = "retained_boundary.rs"]
mod boundary;
#[path = "rotation_evidence.rs"]
mod evidence;
#[path = "rotation_fees.rs"]
mod fee_audit;

// Exactly three epoch handoffs plus the first real customer payment under the
// third successor authority. The scenario submits no later Global work.
const ROTATION_HISTORY_BOUND: u64 = 3 * EPOCH + 1;

// Both owners approve the same expiry before Begin. Only the Global decision
// must fit this window. The banks may deliver that decision after rotation.
const ROTATION_DECISION_SECS: u64 = 300;

// Customer payments use the Global root's existing universal data space.
fn customer_asset() -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(
        DomainId::try_new("rotation", "universal").unwrap(),
        "credit".parse().unwrap(),
    )
}
fn customer() -> AccountId {
    amx::account(&amx::key(0xAB))
}

fn global_root() -> Result<amx::Root> {
    let npos = SumeragiNposParameters {
        epoch_length_blocks: NonZeroU64::new(EPOCH).unwrap(),
        max_validators: 7,
        min_self_bond: 1_000_u64.into(),
        evidence_horizon_blocks: EPOCH * 2,
        slashing_delay_blocks: 1,
        ..Default::default()
    };
    npos.validate().map_err(|error| eyre!(error))?;
    let api_token = amx::listener_credential()?;
    let mut builder = NetworkBuilder::new()
        .with_api_token(api_token.clone())
        .with_peers(4)
        .with_max_validator_capacity(7)
        .with_auto_populated_trusted_peers()
        .with_npos_consensus()
        .with_base_seed("native-amx-real-four-seven-four")
        .with_genesis_keypair(amx::genesis_key(0))
        .with_block_cadence(Duration::from_millis(amx::CADENCE_MS))
        .with_peer_startup_timeout(Duration::from_mins(20))
        .with_npos_genesis_bootstrap(1_000_u64.into())
        .with_committee_validator_p2p_bootstrap(CommitteeValidatorP2pBootstrap::new(4)?)?
        .with_genesis_instruction(SetParameter::new(Parameter::Sumeragi(
            SumeragiParameter::EpochLengthBlocks(NonZeroU64::new(EPOCH).unwrap()),
        )))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            npos.into_custom_parameter(),
        )))
        .with_genesis_instruction(Register::account(Account::new(amx::account(&amx::relay(
            0,
        )))))
        .with_genesis_instruction(Register::account(Account::new(customer())))
        .with_genesis_instruction(Register::domain(Domain::new(DomainId::try_new(
            "rotation",
            "universal",
        )?)))
        .with_genesis_instruction(Register::asset_definition(AssetDefinition::numeric(
            customer_asset(),
            "Rotation customer credit",
            AssetBalancePolicy::Global,
            Some(DomainId::try_new("rotation", "universal")?),
        )))
        .with_genesis_instruction(Mint::asset_quantity(
            10_000_u32,
            AssetId::of(customer_asset(), ALICE_ID.clone()),
        ))
        .with_genesis_instruction(Grant::account_permission(
            iroha_executor_data_model::permission::query::CanReadAllLedgerData,
            amx::account(&amx::genesis_key(0)),
        ))
        .with_genesis_instruction(iroha_data_model::isi::SetParameter::new(
            iroha_data_model::parameter::Parameter::Custom({
                let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
                fees.fee_sink_account_id = iroha_test_samples::ALICE_ID.clone();
                fees.base_fee = ("1").parse().expect("explicit fixture fee quantity");
                fees.per_byte_fee = ("0").parse().expect("explicit fixture fee quantity");
                fees.per_instruction_fee = ("0").parse().expect("explicit fixture fee quantity");
                fees.per_gas_unit_fee = ("0").parse().expect("explicit fixture fee quantity");
                fees.into_custom_parameter()
                    .expect("explicit signed fixture fee policy")
            }),
        ))
        .with_config_layer(|layer| {
            layer
                .write(["nexus", "staking", "max_validators"], 8_i64)
                .write(
                    ["nexus", "storage", "local_budget_bytes"],
                    1024_i64 * 1024 * 1024,
                )
                .write(["logger", "filter"], "info,iroha_core::sumeragi=debug");
        });
    for name in ["ivm_gas_accepted_assets", "ivm_gas_units_per_gas"] {
        builder = builder.with_genesis_instruction(SetParameter::new(Parameter::Custom(
            CustomParameter::new(
                name.parse()?,
                iroha_primitives::json::Json::new(norito::json::Value::Array(vec![])),
            ),
        )));
    }
    amx::Root::from_network(
        0,
        builder.build(),
        ConsensusMode::Npos,
        api_token,
        amx::BankFeeProfile::Metered,
    )
}

fn operators(network: &Network) -> Result<BTreeMap<PeerId, Operator>> {
    network
        .validators()
        .iter()
        .chain(network.committee_validators())
        .map(|peer| {
            let account = peer.account_id();
            let client = rebind_blocking_client(
                &network.validators()[0]
                    .client_for(&account, peer.streaming_key_pair().private_key().clone()),
                |builder| builder.transaction_status_timeout = WAIT,
            );
            Ok((
                peer.id(),
                Operator {
                    account,
                    peer: peer.id(),
                    consensus_key: peer
                        .bls_key_pair()
                        .ok_or_else(|| eyre!("real BLS candidate key absent"))?
                        .clone(),
                    pop: peer
                        .bls_pop()
                        .ok_or_else(|| eyre!("real BLS possession proof absent"))?
                        .to_vec(),
                    client,
                },
            ))
        })
        .collect()
}

#[cfg(unix)]
fn install_genesis_custody(
    global: &amx::Root,
    runtime: &tokio::runtime::Runtime,
    workload: &rotation_payments::CustomerWorkload,
) -> Result<(DisposableGenesisDkgOutput, BTreeMap<PeerId, Vec<u8>>)> {
    let admin = global.network.client();
    let network = &global.network;
    let hash = global.pins.genesis_hash;
    let network_id = network.network_id();
    let scope = global.scope;
    // Keep the ceremony future out of Runtime::block_on's generic stack frame.
    // Each owned customer payment is supervised on a default Tokio worker.
    runtime.block_on(Box::pin(async {
        network.start_all().await?;
        let bundle = network.native_genesis_provisioning_bundle()?;
        ensure!(bundle.block_hash == hash);
        let dkg = Box::pin(run_disposable_genesis_dkg(
            network,
            finality_limits(),
            5,
            |height, _, deadline| {
                let admin = admin.clone();
                async move {
                    advance_exact_genesis_phase_with_workload(
                        network,
                        height,
                        deadline,
                        Some(workload),
                    )
                    .await?;
                    read_on_dedicated_thread(move || {
                        read_genesis_dkg_finality_chain(
                            &admin, network_id, hash, height, deadline, scope,
                        )
                    })
                    .await
                }
            },
        ))
        .await?;
        let install: Vec<InstructionBox> =
            norito::json::from_slice(&fs::read(&dkg.install_instruction_path)?)?;
        ensure!(install.len() == 1);
        read_on_dedicated_thread({
            let admin = admin.clone();
            move || {
                committee_status::submit_and_observe_until(
                    &admin,
                    &admin,
                    Instant::now() + WAIT,
                    |bounded| {
                        bounded.submit_all(install, FeePaymentIntent::authority(vec![], None))
                    },
                )
            }
        })
        .await?;
        network.shutdown().await;
        let catalogs = stage_genesis_brokers(network, &dkg).await?;
        network.start_all().await?;
        network.ensure_blocks(5).await?;
        Ok((dkg, catalogs))
    }))
}

#[cfg(unix)]
fn deliver_boundary(
    exchange: &amx::Exchange,
    height: u64,
    epoch: u64,
    current: usize,
    next: usize,
    generation: u64,
    activation: Option<(&ValidatorCommitteePreparationV1, &PreparedRotation)>,
) -> Result<evidence::BoundaryId> {
    let global = &exchange.roots[0];
    let original = exchange
        .runtime
        .block_on(evidence::global_at(global, height, None))?;
    evidence::assert_boundary(&original, epoch, current, next, generation)?;
    let decided = &original
        .commitment()
        .schedule
        .boundary
        .as_ref()
        .ok_or_else(|| eyre!("missing certified AMX handoff"))?
        .next;
    if let Some((frozen, prepared)) = activation {
        verify_activation(decided, frozen, prepared)?;
    } else {
        ensure!(
            height == SELECTION
                && decided.authorization.decision == ValidatorEpochDecisionV1::Retain
        );
    }
    eprintln!(
        "verified AMX Global handoff height={height} epoch={epoch} voters={current}->{next} generation={generation} successor={:?}",
        decided
            .committee
            .iter()
            .map(|seat| &seat.validator)
            .collect::<Vec<_>>()
    );
    let budget = iroha_allocation::AllocationBudget::new(32 * 1024 * 1024);
    let action = boundary::boundary_delivery(
        &original,
        global.network.network_id(),
        amx::DATASPACES[1],
        epoch,
        &budget,
    )?;
    amx::submit(
        &exchange.roots[2],
        &amx::genesis_key(2),
        vec![action],
        &exchange.runtime,
    )?;
    let certificate = original
        .block()
        .commit_certificate()
        .ok_or_else(|| eyre!("missing original Global boundary certificate"))?;
    Ok(evidence::BoundaryId::new(
        certificate.consensus_header(),
        certificate.result_preimage(),
    ))
}

// Release the historical finality verifier and result before nested child pre-execution.
fn parent_registration_sources(
    global: &amx::Root,
    runtime: &tokio::runtime::Runtime,
) -> Result<(Vec<u8>, Vec<u8>)> {
    let successor = runtime.block_on(evidence::global_at(global, 2, None))?;
    amx::authenticated_parent_sources(global, runtime, &successor)
}

#[test]
#[ignore = "16 actual processes, real all-seat DKG and paid 4→7→4 workload; needs three isolated network permits"]
#[cfg(unix)]
fn original_epoch_zero_commit_releases_paid_escrow_after_real_four_seven_four_rotation_and_restart()
-> Result<()> {
    let _descriptor_slots = iroha_test_network::reserve_disposable_ceremony_descriptors()?;
    ensure!(
        std::env::var("IROHA_TEST_NETWORK_PARALLELISM")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(1)
            >= 3
            && std::env::var_os("IROHA_TEST_SERIALIZE_NETWORKS").is_none(),
        "requires three network permits and --test-threads=1"
    );
    init_instruction_registry();
    let mut setup = prepare_rotation_exchange()?;
    recover_original_decision_after_rotation(&mut setup)
}

// Retain only the durable owners between phases. The original test held its
// later proof and rotation frames while native genesis was still executing.
#[cfg(unix)]
struct RotationSetup {
    exchange: amx::Exchange,
    dkg: DisposableGenesisDkgOutput,
    catalogs: BTreeMap<PeerId, Vec<u8>>,
    admin: iroha::blocking::Client,
    operators: BTreeMap<PeerId, Operator>,
    workload: rotation_payments::CustomerWorkload,
}

// Keep durable setup owners behind one box in the test wrapper. Preparation
// returns before recovery acquires its proof temporaries; the recovery phase
// borrows this same setup without moving the large Exchange through the wrapper.
#[inline(never)]
#[cfg(unix)]
fn prepare_rotation_exchange() -> Result<Box<RotationSetup>> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let global = global_root()?;
    let customer_journal = global.network.env_dir().join("rotation-customer-workflows");
    let workload = rotation_payments::CustomerWorkload::new(
        &global.pins,
        &global.genesis_wire,
        customer_asset(),
        customer(),
        amx::fee_intent(),
        customer_journal,
        NonZeroU64::new(ROTATION_HISTORY_BOUND).unwrap(),
    )?;
    let (dkg, catalogs) = install_genesis_custody(&global, &runtime, &workload)?;
    let admin = global.network.client();
    let operators = operators(&global.network)?;
    // Legitimate bootstrap funding follows the actual genesis custody installation.
    // It is not height padding and never bypasses the committed fee policy.
    let funding = [amx::genesis_key(0), amx::relay(0)]
        .into_iter()
        .map(|key| {
            Transfer::asset_quantity(
                AssetId::of(amx::fee_asset(), ALICE_ID.clone()),
                100_000_u32,
                amx::account(&key),
            )
            .into()
        })
        .collect::<Vec<InstructionBox>>();
    admin.submit_all(funding, amx::fee_intent())?;
    let candidates = global
        .network
        .committee_validators()
        .iter()
        .map(|peer| operators[&peer.id()].clone())
        .collect::<Vec<_>>();
    let escrow = validator_xor_escrow(&global.network.genesis(), &amx::fee_asset())?;
    admit_candidates(
        &admin,
        &candidates,
        false,
        global.network.network_id(),
        &amx::fee_asset(),
        &escrow,
    )?;
    let (genesis, successor) = parent_registration_sources(&global, &runtime)?;
    let exchange = amx::Exchange::attach(
        global,
        runtime,
        &genesis,
        &successor,
        [
            amx::BankFeeProfile::Metered,
            amx::BankFeeProfile::UnfundedRelay,
        ],
        43_200_000,
        amx::InitialRelays::All,
    )?;
    Ok(Box::new(RotationSetup {
        exchange,
        dkg,
        catalogs,
        admin,
        operators,
        workload,
    }))
}

// Only the original obligation owners cross phases. The old certified decision is
// moved out of its first verified receipt, never reconstructed from later State.
struct FrozenRotationPayment {
    transaction: iroha_data_model::sumeragi_amx::AmxTransactionV1,
    approvals: [iroha_data_model::sumeragi_amx::AmxDebitApprovalV1; 2],
    original_prepare: evidence::PendingCarrier,
    prepare_fee: Quantity,
    original_pending: evidence::PendingCarrier,
    old_decision: iroha_data_model::sumeragi_amx::AmxCertifiedBlockV1,
}

struct RotationReceipts {
    settled: Box<amx::ExchangeReceipt>,
    rejected_replay: amx::CarrierReceipt,
}

#[cfg(unix)]
struct FirstRotationHandoff {
    boundaries: [evidence::BoundaryId; 2],
    first: PreparedRotation,
    survivors: BTreeSet<PeerId>,
}

// Prepared custody retains owner-private credential directories. Keep both exact
// ceremony owners alive through bank restart, fee audit and the final idle check.
#[cfg(unix)]
struct RetainedRotationCustody {
    boundaries: [evidence::BoundaryId; 3],
    _second: PreparedRotation,
    _first: PreparedRotation,
}

// Keep only durable owners on this orchestration frame. Each completed ceremony
// and proof acquisition frame returns before the next phase is entered.
#[inline(never)]
#[cfg(unix)]
fn recover_original_decision_after_rotation(setup: &mut RotationSetup) -> Result<()> {
    let pending = freeze_original_rotation_payment(&mut setup.exchange)?;
    let first = perform_first_rotation_handoff(setup, &pending)?;
    let custody = perform_second_rotation_handoff(setup, &pending, first)?;
    let receipts = release_original_rotation_payment(&mut setup.exchange, &pending)?;
    let handoffs = evidence::wait_bank_handoffs(&setup.exchange, &custody.boundaries)?;
    verify_final_rotation_effects(
        &setup.exchange,
        &setup.workload,
        &pending,
        &receipts,
        &handoffs,
        &custody.boundaries,
    )
}

#[inline(never)]
fn freeze_original_rotation_payment(
    exchange: &mut amx::Exchange,
) -> Result<Box<FrozenRotationPayment>> {
    // The P0 test deliberately pauses this real service between signing and
    // delivery. Give its ordinary bounded retry owner enough scheduling room to
    // capture the original identity; do not change its eight-dispatch contract.
    exchange.roots[0].relay_layer = std::mem::take(&mut exchange.roots[0].relay_layer)
        .write(["amx_relay", "poll_interval_ms"], 5_000_i64);
    exchange
        .runtime
        .block_on(exchange.roots[0].restart_service())?;
    let (transaction, approvals) = exchange.begin(ROTATION_DECISION_SECS, 0xA3, false)?;
    let original_prepare =
        evidence::pause_with_pending(exchange, transaction.id()?, PendingKind::Prepare)?;
    let prepare_fee = evidence::native_carrier_fee(&exchange.roots[2], &original_prepare)?;
    amx::submit(
        &exchange.roots[2],
        &amx::genesis_key(2),
        vec![
            Transfer::asset_quantity(
                AssetId::with_scope(
                    amx::fee_asset(),
                    amx::account(&amx::genesis_key(2)),
                    AssetBalanceScope::Dataspace(amx::DATASPACES[1]),
                ),
                prepare_fee.clone(),
                amx::account(&amx::relay(2)),
            )
            .into(),
        ],
        &exchange.runtime,
    )?;
    evidence::assert_preserved(
        exchange,
        transaction.id()?,
        PendingKind::Prepare,
        &original_prepare,
    )?;
    exchange
        .runtime
        .block_on(exchange.roots[0].restart_service())?;
    let tx = transaction.id()?;
    let mut original = exchange
        .observe(
            &transaction,
            &approvals,
            AmxOutcomeV1::Commit,
            [true, false],
        )
        .inspect_err(|_| {
            for root in &exchange.roots {
                if amx::progress::report_epoch_zero(root, tx, EPOCH).is_err() {
                    eprintln!(
                        "verified epoch-zero root={} progress unavailable",
                        root.index
                    );
                }
            }
        })?;
    let old_decision = original.decisions[0]
        .take()
        .ok_or_else(|| eyre!("actual epoch-zero decision proof absent"))?;
    let global_client = exchange.roots[0].client(&amx::relay(0));
    let global_tip = exchange
        .runtime
        .block_on(crate::status_poll::read_once(
            global_client.client().torii_request_timeout(),
            || async {
                global_client
                    .client()
                    .status()
                    .get()
                    .await
                    .map_err(Into::into)
            },
        ))
        .map_err(|error| error.wrap_err("reading the Global tip after Bank A settled"))?
        .blocks;
    ensure!(
        global_tip < EPOCH,
        "initial payment must be decided in epoch zero"
    );
    let certified =
        exchange
            .runtime
            .block_on(evidence::global_at(&exchange.roots[0], global_tip, None))?;
    ensure!(certified.commitment().schedule.current.authorization.epoch == 0);
    // Prepare exhausted its own account. The separately signed Settle cannot
    // debit principal or fees until its recovery key is funded after rotation.
    let original_pending =
        evidence::pause_with_pending(exchange, transaction.id()?, PendingKind::Settle)?;
    evidence::wait_frozen_obligation(
        exchange,
        &transaction,
        &approvals[1],
        &original_prepare,
        &prepare_fee,
    )?;
    Ok(Box::new(FrozenRotationPayment {
        transaction,
        approvals,
        original_prepare,
        prepare_fee,
        original_pending,
        old_decision,
    }))
}

#[inline(never)]
#[cfg(unix)]
fn perform_first_rotation_handoff(
    setup: &RotationSetup,
    pending: &FrozenRotationPayment,
) -> Result<FirstRotationHandoff> {
    let RotationSetup {
        exchange,
        dkg,
        catalogs,
        admin,
        operators,
        workload,
    } = setup;
    let FrozenRotationPayment {
        transaction,
        original_pending,
        ..
    } = pending;
    let initial = exchange.roots[0]
        .network
        .validators()
        .iter()
        .map(NetworkPeer::id)
        .collect::<Vec<_>>();
    exchange.runtime.block_on(advance_to_height_with_workload(
        &exchange.roots[0].network,
        &initial,
        SELECTION + 1,
        Some(workload),
    ))?;
    let retained = deliver_boundary(exchange, SELECTION, 0, 4, 4, 0, None)?;
    let preparation = exchange
        .runtime
        .block_on(read_validator_committee(admin, 2))?
        .selected
        .ok_or_else(|| eyre!("real seven-seat preparation absent"))?
        .transition
        .preparation;
    ensure!(preparation.committee.len() == 7 && preparation.selection_height == SELECTION);
    let current = genesis_current_custody(dkg, catalogs)?;
    let first = exchange
        .runtime
        .block_on(execute_rotation_preparation_with_workload(
            &exchange.roots[0].network,
            admin,
            operators,
            &preparation,
            &RotationSignerCustody {
                current_custody: &current,
                provider_revision: 2,
                missing_custody: None,
            },
            exchange.roots[0].pins.genesis_hash,
            Some(workload),
        ))?;
    // The real DKG owner restarts peers with ordinary config; the intentionally
    // paused AMX service stays absent while its exact journal remains on disk.
    evidence::assert_preserved(
        exchange,
        transaction.id()?,
        PendingKind::Settle,
        original_pending,
    )?;
    let survivors = first
        .target
        .iter()
        .take(4)
        .cloned()
        .collect::<BTreeSet<_>>();
    for (peer, owner) in operators {
        if survivors.contains(peer) {
            continue;
        }
        committee_status::submit_and_observe_until(
            &owner.client,
            admin,
            Instant::now() + WAIT,
            |bounded| {
                bounded.submit(
                    ExitPublicLaneValidator {
                        lane_id: LaneId::SINGLE,
                        validator: owner.account.clone(),
                        release_at_ms: committee_staking::finite_release_deadline(
                            EPOCH * amx::CADENCE_MS,
                        )?,
                    },
                    FeePaymentIntent::authority(vec![], None),
                )
            },
        )?;
    }
    exchange.runtime.block_on(advance_to_height_with_workload(
        &exchange.roots[0].network,
        &initial,
        CUTOFF,
        Some(workload),
    ))?;
    let expanded = deliver_boundary(exchange, CUTOFF, 1, 4, 7, 1, Some((&preparation, &first)))?;
    exchange.runtime.block_on(advance_to_height_with_workload(
        &exchange.roots[0].network,
        &first.target,
        TARGET_FIRST,
        Some(workload),
    ))?;
    Ok(FirstRotationHandoff {
        first,
        survivors,
        boundaries: [retained, expanded],
    })
}

#[inline(never)]
#[cfg(unix)]
fn perform_second_rotation_handoff(
    setup: &RotationSetup,
    pending: &FrozenRotationPayment,
    handoff: FirstRotationHandoff,
) -> Result<Box<RetainedRotationCustody>> {
    let RotationSetup {
        exchange,
        admin,
        operators,
        workload,
        ..
    } = setup;
    let FrozenRotationPayment {
        transaction,
        original_pending,
        ..
    } = pending;
    let FirstRotationHandoff {
        first,
        survivors,
        boundaries: [retained, expanded],
    } = handoff;
    // The first handoff authenticated the expanded roster. Read its next
    // selection through a current voter even if the genesis ingress retired.
    let voter = survivors
        .first()
        .ok_or_else(|| eyre!("missing current voter for the return preparation"))?;
    let ingress = exact_process_roster(&exchange.roots[0].network, std::slice::from_ref(voter))?[0];
    let admin = committee_status::rotation_client(admin, &ingress.client())?;
    let return_preparation = exchange
        .runtime
        .block_on(read_validator_committee(&admin, 3))?
        .selected
        .ok_or_else(|| eyre!("real four-seat return preparation absent"))?
        .transition
        .preparation;
    ensure!(
        return_preparation
            .committee
            .iter()
            .map(|seat| seat.validator.clone())
            .collect::<BTreeSet<_>>()
            == survivors
    );
    let current = prepared_current_custody(&first.prepared)?;
    let second = exchange
        .runtime
        .block_on(execute_rotation_preparation_with_workload(
            &exchange.roots[0].network,
            &admin,
            operators,
            &return_preparation,
            &RotationSignerCustody {
                current_custody: &current,
                provider_revision: 3,
                missing_custody: None,
            },
            exchange.roots[0].pins.genesis_hash,
            Some(workload),
        ))?;
    // The real DKG owner restarts peers with ordinary config; the intentionally
    // paused AMX service stays absent while its exact journal remains on disk.
    evidence::assert_preserved(
        exchange,
        transaction.id()?,
        PendingKind::Settle,
        original_pending,
    )?;
    exchange.runtime.block_on(advance_to_height_with_workload(
        &exchange.roots[0].network,
        &first.target,
        TARGET_LAST,
        Some(workload),
    ))?;
    let restored = deliver_boundary(
        exchange,
        TARGET_LAST,
        2,
        7,
        4,
        2,
        Some((&return_preparation, &second)),
    )?;
    exchange.runtime.block_on(advance_to_height_with_workload(
        &exchange.roots[0].network,
        &second.target,
        TARGET_LAST + 1,
        Some(workload),
    ))?;
    Ok(Box::new(RetainedRotationCustody {
        boundaries: [retained, expanded, restored],
        _second: second,
        _first: first,
    }))
}

#[inline(never)]
fn release_original_rotation_payment(
    exchange: &mut amx::Exchange,
    pending: &FrozenRotationPayment,
) -> Result<RotationReceipts> {
    let FrozenRotationPayment {
        transaction,
        approvals,
        original_prepare,
        prepare_fee,
        original_pending,
        old_decision,
    } = pending;
    exchange.runtime.block_on(exchange.roots[2].restart_all())?;
    evidence::wait_frozen_obligation(
        exchange,
        transaction,
        &approvals[1],
        original_prepare,
        prepare_fee,
    )?;
    evidence::assert_preserved(
        exchange,
        transaction.id()?,
        PendingKind::Settle,
        original_pending,
    )?;
    let settle_fee = evidence::native_carrier_fee(&exchange.roots[2], original_pending)?;
    let funding = amx::submit(
        &exchange.roots[2],
        &amx::genesis_key(2),
        vec![
            Transfer::asset_quantity(
                AssetId::with_scope(
                    amx::fee_asset(),
                    amx::account(&amx::genesis_key(2)),
                    AssetBalanceScope::Dataspace(amx::DATASPACES[1]),
                ),
                // Fund the recovery signer for the original Settle and one
                // separately authorized replay. Prepare remains exhausted.
                settle_fee.checked_add(&settle_fee)?,
                amx::account(&amx::recovery(2)),
            )
            .into(),
        ],
        &exchange.runtime,
    )?
    .height();
    evidence::assert_preserved(
        exchange,
        transaction.id()?,
        PendingKind::Settle,
        original_pending,
    )?;
    exchange
        .runtime
        .block_on(exchange.roots[0].restart_service())?;
    let tx = transaction.id()?;
    eprintln!(
        "AMX bank 1 funding height={funding} fee={settle_fee} original Settle={} wire={} prior_dispatches={} possible_admissions={} state={:?} sequence={} signed_deadline_ms={}",
        original_pending.hash(),
        Hash::new(&original_pending.bytes),
        original_pending.dispatches,
        original_pending.possible_admissions,
        original_pending.state,
        original_pending.sequence,
        original_pending.expires_at_ms
    );
    let recovered = exchange
        .observe(transaction, approvals, AmxOutcomeV1::Commit, [true; 2])
        .inspect_err(|_| {
            // A workflow slot cannot prove a debit or delivery. Report the local
            // dispatch counter separately from both banks' certified executions.
            match evidence::settle_diagnostic(exchange, tx, original_pending) {
                Ok(Some(report)) => eprintln!("AMX bank 1 Settle {report}"),
                Ok(None) => eprintln!("AMX bank 1 original Settle absent from the journal"),
                Err(_) => eprintln!("AMX bank 1 Settle journal unavailable or inconsistent"),
            }
            for bank in &exchange.roots[1..] {
                if amx::progress::report_epoch_zero(
                    bank,
                    tx,
                    fee_audit::MAX_BANK_HISTORY_HEIGHT + 1,
                )
                .is_err()
                {
                    eprintln!("verified AMX bank history unavailable root={}", bank.index);
                }
            }
        })?;
    ensure!(
        recovered.preparations[1].is_some_and(|receipt| receipt.hash == original_prepare.hash()
            && receipt.wire == iroha_crypto::Hash::new(&original_prepare.bytes))
            && recovered.deliveries[1]
                .is_some_and(|receipt| receipt.hash == original_pending.hash()
                    && receipt.wire == iroha_crypto::Hash::new(&original_pending.bytes)),
        "funding must recover the exact signed Prepare and Settle, including their authorization proofs"
    );
    ensure!(
        recovered.decisions[1].as_ref() == Some(old_decision),
        "delayed settlement must retain the exact old certified decision"
    );
    let rejected_replay = evidence::rejected_replay(exchange, original_pending)?;
    let replayed = exchange.observe(transaction, approvals, AmxOutcomeV1::Commit, [true; 2])?;
    assert_same_original_receipts(&recovered, &replayed)?;
    exchange.runtime.block_on(exchange.roots[2].restart_all())?;
    let restarted = exchange.observe(transaction, approvals, AmxOutcomeV1::Commit, [true; 2])?;
    assert_same_original_receipts(&recovered, &restarted)?;
    eprintln!(
        "verified AMX rotation after cold restart Prepare={:?} Settle={:?} rejected_replay={rejected_replay:?}",
        recovered.preparations, recovered.deliveries
    );
    Ok(RotationReceipts {
        settled: Box::new(recovered),
        rejected_replay,
    })
}

#[inline(never)]
fn verify_final_rotation_effects(
    exchange: &amx::Exchange,
    workload: &rotation_payments::CustomerWorkload,
    pending: &FrozenRotationPayment,
    receipts: &RotationReceipts,
    handoffs: &evidence::BankHandoffs,
    boundaries: &[evidence::BoundaryId; 3],
) -> Result<()> {
    let final_heights = exchange.quiescent_heights()?;
    ensure!(
        final_heights[0] == ROTATION_HISTORY_BOUND,
        "the three-handoff workload must end at its exact first successor, without later Global traffic"
    );
    for (root, height) in exchange.roots.iter().zip(final_heights) {
        fee_audit::audit(
            root,
            height,
            &exchange.runtime,
            receipts,
            handoffs,
            boundaries,
            workload,
        )?;
    }
    assert_final_customer_effects(exchange, workload, pending)?;
    exchange.assert_no_background_blocks(final_heights)
}

// The final complete-World proof is acquired only after the rotation and fee
// checks finish; it need not enlarge either root construction or ceremony frames.
#[inline(never)]
fn assert_final_customer_effects(
    exchange: &amx::Exchange,
    workload: &rotation_payments::CustomerWorkload,
    pending: &FrozenRotationPayment,
) -> Result<()> {
    // Authenticate aggregate customer effects against the final complete World;
    // a query response or height locator alone cannot establish monetary credit.
    exchange.runtime.block_on(async {
        let cut = amx::fees::world_cut(&exchange.roots[0], ROTATION_HISTORY_BOUND).await?;
        let height = cut
            .attestation
            .body
            .finality_proof
            .block_header
            .height()
            .get();
        ensure!(
            height == ROTATION_HISTORY_BOUND,
            "customer proof left the audited Global tip"
        );
        let begin = pending.transaction.begin()?;
        let final_block = Box::pin(evidence::global_at(
            &exchange.roots[0],
            height,
            Some((&begin, &pending.old_decision)),
        ))
        .await?;
        let world = cut.world_snapshot.authenticate(&final_block)?;
        ensure!(
            world.schema_hash()
                == iroha_core::state::State::native_world_schema_hash_v1().map_err(|e| eyre!(e))?
        );
        world.verify_table_value(
            "world.assets",
            &AssetId::of(customer_asset(), customer()),
            &iroha_data_model::asset::AssetValue::new(workload.credited_units()?),
        )?;
        Ok::<_, eyre::Report>(())
    })?;
    Ok(())
}

fn assert_same_original_receipts(
    expected: &amx::ExchangeReceipt,
    actual: &amx::ExchangeReceipt,
) -> Result<()> {
    ensure!(
        actual == expected,
        "replay and cold bank restart must retain the exact original successful carrier, execution output, fee receipt and certified Decision"
    );
    Ok(())
}
