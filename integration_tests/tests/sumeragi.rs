//! Sumeragi on real peers (`specs/sumeragi_goals.md` S4): four validators over P2P commit
//! transactions, restart, survive a crashed leader, and recover a held observer transport.
#[path = "sumeragi/full_capacity.rs"]
mod full_capacity;
#[path = "kagemusha_network_setup.rs"]
mod kagemusha_network_setup;
#[path = "sumeragi/portable_recovery.rs"]
mod portable_recovery;

use std::time::{Duration, Instant};

use eyre::{Result, bail, ensure, eyre};
use integration_tests::{
    sandbox::{self, SerializedNetwork},
    sync::{sumeragi_statuses_applied_through_commit, sumeragi_statuses_reach_height},
};
use iroha::data_model::{account::Account, isi::Register, prelude::*, sumeragi::SumeragiStatus};
use iroha_test_network::{
    Network, NetworkBuilder, NetworkPeer, PeerLifecycleEvent, init_instruction_registry,
};
use iroha_test_samples::gen_account_in;
use tokio::{runtime::Runtime, sync::broadcast};

const TEST_NEXUS_LOCAL_STORAGE_BUDGET_BYTES: i64 = 1024 * 1024 * 1024;

fn builder_with_fee(n: usize, sink: AccountId, amount: &str) -> NetworkBuilder {
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.fee_sink_account_id = sink;
    fees.base_fee = amount.parse().expect("fixture fee");
    fees.per_byte_fee = "0".parse().expect("fixture fee");
    fees.per_instruction_fee = "0".parse().expect("fixture fee");
    fees.per_gas_unit_fee = "0".parse().expect("fixture fee");
    NetworkBuilder::new()
        .with_peers(n)
        .with_auto_populated_trusted_peers()
        .with_genesis_instruction(iroha_data_model::isi::SetParameter::new(
            iroha_data_model::parameter::Parameter::Custom(
                fees.into_custom_parameter()
                    .expect("signed fixture fee policy"),
            ),
        ))
        .with_config_layer(|layer| {
            layer.write(
                ["nexus", "storage", "local_budget_bytes"],
                TEST_NEXUS_LOCAL_STORAGE_BUDGET_BYTES,
            );
        })
}

fn builder() -> NetworkBuilder {
    builder_with_fee(4, iroha_test_samples::ALICE_ID.clone(), "0")
}

fn start(name: &str) -> Result<Option<(SerializedNetwork, Runtime)>> {
    init_instruction_registry();
    sandbox::start_network_blocking_or_skip(builder(), name)
}

/// Admission and process closure are part of each real-validator scenario.
fn with_validators(
    started: Option<(SerializedNetwork, Runtime)>,
    runs: [usize; 4],
    scenario: impl FnOnce(&Network, &Runtime) -> Result<()>,
) -> Result<()> {
    let (network, rt) =
        started.ok_or_else(|| eyre!("required Sumeragi network could not start"))?;
    let mut exits = network
        .all_peers()
        .map(NetworkPeer::events)
        .collect::<Vec<_>>();
    let result = if network.validators().len() == runs.len() && exits.len() == runs.len() {
        scenario(&network, &rt)
    } else {
        Err(eyre!("expected exactly four validators"))
    };
    rt.block_on(network.shutdown());
    match (result, checked_exits(&network, &rt, &mut exits, &runs)) {
        (result, Ok(total)) => {
            eprintln!("SUMERAGI_CLEAN_EXITS {total}");
            result
        }
        (Err(cause), Err(error)) => {
            Err(cause.wrap_err(format!("validator cleanup failed: {error:#}")))
        }
        (Ok(()), Err(error)) => Err(error),
    }
}

#[test]
fn skipped_network_cannot_pass_validator_scenarios() {
    let result = with_validators(None, [1; 4], |_, _| panic!("missing network"));
    assert!(result.is_err());
}

#[test]
fn clean_exits_require_one_successful_termination_per_boot() {
    use iroha_test_network::PeerLifecycleEvent::{
        BlockApplied, Killed, ServerStarted, Spawned, Terminated,
    };
    let exited = Terminated {
        status: std::process::ExitStatus::default(),
    };
    let check = |events: &[PeerLifecycleEvent], expected| {
        let (tx, mut rx) = broadcast::channel(8);
        for event in events {
            tx.send(*event).unwrap();
        }
        check_boot_events(&mut rx, expected)
    };
    assert!(check(&[exited], 1).is_ok());
    assert!(check(&[exited, Spawned, exited], 2).is_ok());
    assert!(
        check(
            &[
                exited,
                Spawned,
                ServerStarted,
                BlockApplied { height: 2 },
                exited
            ],
            2
        )
        .is_ok()
    );
    assert!(check(&[exited, Spawned, exited, Spawned, exited], 3).is_ok());
    assert!(check(&[], 1).is_err());
    assert!(check(&[exited], 2).is_err());
    assert!(check(&[exited, exited], 2).is_err());
    assert!(check(&[exited, Spawned], 2).is_err());
    assert!(check(&[Spawned, exited, exited], 2).is_err());
    assert!(check(&[Killed, exited], 1).is_err());
    let (tx, mut lagged) = broadcast::channel(1);
    tx.send(Killed).unwrap();
    tx.send(exited).unwrap();
    assert!(check_boot_events(&mut lagged, 1).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        let failed = Terminated {
            status: std::process::ExitStatus::from_raw(1 << 8),
        };
        assert!(check(&[failed], 1).is_err());
    }
}

/// Every configured peer's Sumeragi status for the all-validator assertions.
fn statuses(network: &Network) -> Vec<Result<SumeragiStatus>> {
    network
        .peers()
        .iter()
        .map(|peer| peer.client().client().get_sumeragi_status())
        .collect()
}

/// Wait for every configured peer except seats the scenario explicitly stopped.
fn wait_for_committed(
    network: &Network,
    height: u64,
    limit: Duration,
    stopped: &[&NetworkPeer],
) -> Result<()> {
    wait_for_progress(
        network,
        height,
        limit,
        stopped,
        sumeragi_statuses_reach_height,
    )
}

/// Keep the original peer set and deadline while polling the requested progress condition.
fn wait_for_progress(
    network: &Network,
    height: u64,
    limit: Duration,
    stopped: &[&NetworkPeer],
    ready: fn(&[Result<SumeragiStatus>], u64) -> Result<bool>,
) -> Result<()> {
    let peers: Vec<_> = network
        .peers()
        .iter()
        .filter(|peer| !stopped.iter().any(|stopped| stopped.id() == peer.id()))
        .collect();
    let deadline = Instant::now() + limit;
    loop {
        let statuses: Vec<_> = peers
            .iter()
            .map(|peer| peer.client().client().get_sumeragi_status())
            .collect();
        if ready(&statuses, height)? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            let summary = statuses
                .iter()
                .map(|status| match status {
                    Ok(status) => format!(
                        "h{}/v{} committed={} applied={} signing={} unanchored={}",
                        status.height,
                        status.view,
                        status.committed_height,
                        status.applied_height,
                        status.is_signing(),
                        status.unanchored
                    ),
                    Err(error) => format!("error: {error}"),
                })
                .collect::<Vec<_>>();
            bail!(
                "peers did not reach the requested progress at height {height} in {limit:?}: {summary:?}"
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The first running peer: clients must not talk to a peer a test shut down (the crashed leader
/// may be any peer, including the first).
fn running_peer(network: &Network) -> Result<&NetworkPeer> {
    network
        .peers()
        .iter()
        .find(|peer| peer.is_running())
        .ok_or_else(|| eyre::eyre!("no peer is running"))
}

fn committed_height(network: &Network) -> Result<u64> {
    Ok(running_peer(network)?
        .client()
        .client()
        .get_sumeragi_status()?
        .committed_height)
}

/// Register a fresh account through a running peer (the client waits until the transaction is
/// applied), then wait until every expected seat commits and applies its block.
fn register_account_everywhere(network: &Network, stopped: &[&NetworkPeer]) -> Result<AccountId> {
    let (account, _) = gen_account_in("wonderland");
    running_peer(network)?.client().submit(
        Register::account(Account::new(account.clone())),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )?;
    let height = committed_height(network)?;
    wait_for_progress(
        network,
        height,
        Duration::from_secs(60),
        stopped,
        sumeragi_statuses_applied_through_commit,
    )?;
    Ok(account)
}

#[test]
fn four_validators_commit_a_transaction() -> Result<()> {
    with_validators(
        start(stringify!(four_validators_commit_a_transaction))?,
        [1; 4],
        |network, _rt| {
            wait_for_committed(network, 1, network.sync_timeout(), &[])?;
            let before = committed_height(network)?;
            register_account_everywhere(network, &[])?;
            let after = committed_height(network)?;
            ensure!(after > before, "the transaction's block is committed");
            for status in statuses(network) {
                let status = status?;
                ensure!(status.is_signing(), "every validator signs: {status:?}");
                ensure!(
                    status.applied_height == status.committed_height,
                    "validator has an unapplied commitment: {status:?}"
                );
            }
            Ok(())
        },
    )
}

/// One validator restarts (records and Kura kept) while the other three commit, catches up and
/// signs again; then the whole cluster restarts and goes on.
#[test]
fn validators_restart_one_and_all() -> Result<()> {
    with_validators(
        start(stringify!(validators_restart_one_and_all))?,
        [2, 3, 2, 2],
        |network, rt| {
            wait_for_committed(network, 1, network.sync_timeout(), &[])?;
            // One validator down: the remaining quorum (3 of 4) commits.
            let restarted = &network.peers()[1];
            rt.block_on(restarted.shutdown());
            register_account_everywhere(network, &[restarted])?;
            let height = committed_height(network)?;
            let layers: Vec<_> = network.config_layers_for_peer(restarted).collect();
            rt.block_on(restarted.start_checked(layers.iter(), None))?;
            wait_for_committed(network, height, Duration::from_secs(60), &[])?;
            register_account_everywhere(network, &[])?;
            // Whole cluster down and up: every validator rebuilds its state from Kura.
            let height = committed_height(network)?;
            for peer in network.peers() {
                rt.block_on(peer.shutdown());
            }
            for peer in network.peers() {
                let layers: Vec<_> = network.config_layers_for_peer(peer).collect();
                rt.block_on(peer.start_checked(layers.iter(), None))?;
            }
            wait_for_committed(network, height, Duration::from_secs(60), &[])?;
            register_account_everywhere(network, &[])?;
            for status in statuses(network) {
                let status = status?;
                ensure!(
                    status.is_signing(),
                    "every validator signs again: {status:?}"
                );
            }
            Ok(())
        },
    )
}

/// The leader of the next round crashes: the others time out, change the view, and commit a
/// transaction under the next leader.
#[test]
fn a_crashed_leader_is_replaced() -> Result<()> {
    with_validators(
        start(stringify!(a_crashed_leader_is_replaced))?,
        [1; 4],
        |network, rt| {
            wait_for_committed(network, 1, network.sync_timeout(), &[])?;
            let status = network.client().client().get_sumeragi_status()?;
            let leader = status
                .leader
                .clone()
                .ok_or_else(|| eyre::eyre!("no leader while awaiting: {status:?}"))?;
            let leader_peer = network
                .peers()
                .iter()
                .find(|peer| peer.id().public_key() == &leader)
                .ok_or_else(|| eyre::eyre!("the leader {leader} is not a peer"))?;
            rt.block_on(leader_peer.shutdown());
            let started = Instant::now();
            register_account_everywhere(network, &[leader_peer])?;
            eprintln!(
                "committed without the crashed leader in {:?}",
                started.elapsed()
            );
            Ok(())
        },
    )
}

#[cfg(unix)]
#[path = "nexus/atomic_private_settlement_transport.rs"]
mod transport_evidence;

#[cfg(unix)]
#[path = "support/rs16_validator_loss.rs"]
mod rs16_validator_loss;

#[cfg(unix)]
#[path = "support/rs16_local_state.rs"]
mod rs16_local_state;

#[cfg(unix)]
#[path = "support/rs16_row_source.rs"]
mod rs16_row_source;

#[cfg(unix)]
#[path = "support/rs16_threshold_evidence.rs"]
mod rs16_threshold_evidence;

#[cfg(unix)]
#[path = "support/rs16_last_row.rs"]
mod rs16_last_row;

#[cfg(target_os = "macos")]
#[path = "support/rs16_repair_profile.rs"]
mod rs16_repair_profile;

/// Opaque inbound transport hold, not selective RS16 row withholding or a
/// Byzantine-node switch. Finality is verified independently from original
/// genesis; the actual observer process must subsequently acquire signed rows.
#[cfg(unix)]
#[test]
fn observer_transport_hold_preserves_signed_rs16_custody_and_paid_finality() -> Result<()> {
    use iroha_test_network::{ObserverP2pBootstrap, ObserverSlowReaderRelayConfig};
    use iroha_test_samples::{ALICE_ID, BOB_ID};
    use rs16_hold::{balances, certified_at, exact_processes, observer_held, supply, wait_applied};

    init_instruction_registry();
    let recipe = builder_with_fee(4, BOB_ID.clone(), "1")
        .with_base_seed(stringify!(
            observer_transport_hold_preserves_signed_rs16_custody_and_paid_finality
        ))
        .with_observer_p2p_bootstrap(ObserverP2pBootstrap::new(1)?)?
        .with_observer_slow_reader_relays(ObserverSlowReaderRelayConfig::new(
            1_024,
            Duration::from_millis(1),
        )?)?
        .with_config_layer(|layer| {
            layer.write(["logger", "format"], "json");
        });
    let Some((network, rt)) = sandbox::start_network_blocking_or_skip(
        recipe,
        stringify!(observer_transport_hold_preserves_signed_rs16_custody_and_paid_finality),
    )?
    else {
        bail!("required real-process transport hold cannot skip network startup");
    };
    // Each receiver and PID belongs to one original peer/run, before paid work.
    let mut exits = network
        .all_peers()
        .map(NetworkPeer::events)
        .collect::<Vec<_>>();
    let result = (|| -> Result<()> {
        ensure!(
            network.validators().len() == 4
                && network.observers().len() == 1
                && network.all_peers().count() == 5
                && network.topology_entries().len() == 4,
            "hold fixture must be four voters plus one signed nonvoting replica"
        );
        let original = exact_processes(&network, &rt)?;
        let observer = &network.observers()[0];
        let fee_asset = iroha_config::parameters::defaults::nexus::fees::fee_asset_id()
            .parse::<AssetDefinitionId>()?;
        let fee_ids = [
            AssetId::new(fee_asset.clone(), ALICE_ID.clone()),
            AssetId::new(fee_asset, BOB_ID.clone()),
        ];
        let warm_deadline = Instant::now() + Duration::from_secs(60);
        wait_applied(&network, 1, warm_deadline, true)?;
        let (warm, _) = gen_account_in("wonderland");
        network.validators()[0]
            .client()
            .with_request_deadline(warm_deadline)?
            .submit(
                Register::account(Account::new(warm.clone())),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )?;
        // The status snapshot can trail the Applied finality the submission waited for, so
        // read it until it shows the warmup block, within the same deadline.
        let baseline = loop {
            let applied = network.validators()[0]
                .client()
                .with_request_deadline(warm_deadline)?
                .client()
                .get_sumeragi_status()?
                .applied_height;
            if applied > 1 {
                break applied;
            }
            ensure!(
                Instant::now() < warm_deadline,
                "warmup must execute nonempty paid work"
            );
            std::thread::sleep(Duration::from_millis(100));
        };
        wait_applied(&network, baseline, warm_deadline, true)?;
        let before = balances(&network, &fee_ids, warm_deadline)?;
        let supply_before = supply(&network, fee_ids[0].definition(), warm_deadline)?;
        let baseline_certified = certified_at(&network, observer, baseline, warm_deadline)?;
        ensure!(
            rs16_local_state::account_present(
                observer,
                &rt,
                &warm,
                &baseline_certified,
                warm_deadline
            )? && rs16_local_state::balances(
                observer,
                &rt,
                &fee_ids,
                &baseline_certified,
                warm_deadline
            )? == before,
            "warm observer must locally apply the warm account and funded fee ledger"
        );
        let established = network
            .observer_slow_reader_relay_stats_for(&observer.id())
            .ok_or_else(|| eyre!("observer relay source missing"))?;
        ensure!(
            established.accepted_connections > 0
                && established.upstream_connections > 0
                && established.delayed_reads > 0
                && established.forwarded_to_observers_bytes > 0,
            "hold requires established inbound ciphertext traffic"
        );
        observer_held(observer, baseline, warm_deadline)?;
        let deadline = Instant::now() + Duration::from_secs(60);
        // Acquisition, fresh paid execution, hold, release and finality retain
        // this one original transport deadline, including quiescence wait.
        let pause = rt
            .block_on(async {
                tokio::time::timeout_at(
                    tokio::time::Instant::from_std(deadline),
                    network.pause_observer_slow_reader_relays(),
                )
                .await
            })?
            .ok_or_else(|| eyre!("observer relay hook missing"))?;
        let held_bytes = network
            .observer_slow_reader_relay_stats_for(&observer.id())
            .unwrap()
            .forwarded_to_observers_bytes;
        let held_at = Instant::now();
        let (fresh, _) = gen_account_in("wonderland");
        let transaction = network.validators()[0]
            .client()
            .with_request_deadline(deadline)?
            .submit(
                Register::account(Account::new(fresh.clone())),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )?;
        let target = baseline
            .checked_add(1)
            .ok_or_else(|| eyre!("height overflow"))?;
        wait_applied(&network, target, deadline, false)?;
        observer_held(observer, baseline, deadline)?;
        ensure!(
            !rs16_local_state::account_present(
                observer,
                &rt,
                &fresh,
                &baseline_certified,
                deadline
            )? && rs16_local_state::balances(
                observer,
                &rt,
                &fee_ids,
                &baseline_certified,
                deadline
            )? == before,
            "held observer locally applied fresh paid account work or its fee changes"
        );
        let after = balances(&network, &fee_ids, deadline)?;
        let supply_after = supply(&network, fee_ids[0].definition(), deadline)?;
        let fee = iroha_primitives::numeric::Quantity::from(1_u32);
        // Current direct Nexus settlement burns the real fee. A credited sink
        // would preserve supply and cannot qualify this monetary observation.
        ensure!(
            before[0].checked_sub(&after[0])? == fee
                && after[1] == before[1]
                && supply_before.checked_sub(&supply_after)? == fee,
            "fresh work must burn exactly one funded fee without crediting the sink: balances {before:?} -> {after:?}, supply {supply_before} -> {supply_after}"
        );
        let certified = certified_at(&network, &network.validators()[0], target, deadline)?;
        ensure!(
            certified.committed().block().has_results()
                && certified
                    .committed()
                    .block()
                    .external_transactions()
                    .any(|tx| tx.hash() == transaction),
            "certified held-height carrier must contain the actual paid transaction"
        );
        let block = certified.committed().block();
        let mut settled = 0;
        for index in 0..block.network_entrypoint_count() {
            let Some(TransactionEntrypoint::External(input)) = block.network_entrypoint_at(index)
            else {
                continue;
            };
            if input.hash() != transaction {
                continue;
            }
            let (_, output) = block
                .network_output_at(u32::try_from(index)?)
                .ok_or_else(|| eyre!("paid RS16 input has no original execution output"))?;
            let receipt = output
                .result
                .nexus_fee_receipt()
                .ok_or_else(|| eyre!("paid RS16 output omitted its actual fee receipt"))?;
            ensure!(
                output.result.0.is_ok()
                    && receipt.source_id
                        == *iroha_crypto::Hash::from(input.hash_as_entrypoint()).as_ref()
                    && receipt.block_height == target
                    && receipt.fee_asset_id == *fee_ids[0].definition()
                    && receipt.debit_source
                        == iroha_data_model::nexus::FeeDebitSource::Account(ALICE_ID.clone())
                    && receipt.fee_amount == fee
                    && matches!(
                        receipt.settlement,
                        iroha_data_model::block::consensus::NexusFeeSettlementV1::Burn
                    ),
                "certified RS16 execution must bind the same successful authority-paid fee burn"
            );
            settled += 1;
        }
        ensure!(
            settled == 1,
            "paid RS16 input must have exactly one fee output"
        );
        // A fixed bounded observation interval after committee finality confirms
        // the guard is still held; it never manufactures another block.
        let hold_end = Instant::now() + Duration::from_secs(1);
        ensure!(
            hold_end < deadline,
            "hold interval cannot extend the original deadline"
        );
        loop {
            observer_held(observer, baseline, deadline)?;
            ensure!(
                network
                    .observer_slow_reader_relay_stats_for(&observer.id())
                    .unwrap()
                    .forwarded_to_observers_bytes
                    == held_bytes,
                "acknowledged pause forwarded new ciphertext"
            );
            if Instant::now() >= hold_end {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        exact_processes(&network, &rt).and_then(|current| {
            ensure!(
                current == original,
                "original peer PID/run custody changed during hold"
            );
            Ok(())
        })?;
        let held_for = held_at.elapsed();
        drop(pause);
        wait_applied(&network, target, deadline, true)?;
        let observer_certified = certified_at(&network, observer, target, deadline)?;
        ensure!(
            balances(&network, &fee_ids, deadline)? == after
                && supply(&network, fee_ids[0].definition(), deadline)? == supply_after
                && rs16_local_state::balances(
                    observer,
                    &rt,
                    &fee_ids,
                    &observer_certified,
                    deadline
                )? == after,
            "released observer must locally apply the same fee debit and unchanged sink balance"
        );
        ensure!(
            rs16_local_state::account_present(
                observer,
                &rt,
                &fresh,
                &observer_certified,
                deadline
            )?,
            "released observer must locally apply that same account work"
        );
        ensure!(
            observer_certified.committed().block_hash() == certified.committed().block_hash()
                && observer_certified.committed().core_hash() == certified.committed().core_hash()
                && observer_certified.committed().result() == certified.committed().result()
                && observer_certified.committed().header() == certified.committed().header(),
            "observer substituted another certified block/result after release"
        );
        // Different honest exact-quorum certificate bytes are permissible; the
        // independently authenticated header, result and original body agree.
        let roster =
            rs16_hold::TransportRoster::from_peers(network.all_peers().map(NetworkPeer::id))?;
        let evidence = rs16_hold::verify_peer_rows(
            &network,
            &rt,
            &roster,
            observer,
            original[4],
            &observer_certified,
            deadline,
        )?;
        ensure!(
            exact_processes(&network, &rt)? == original,
            "peer process/run changed on release"
        );
        ensure!(
            network
                .observer_slow_reader_relay_stats_for(&observer.id())
                .unwrap()
                .forwarded_to_observers_bytes
                > held_bytes,
            "release did not resume actual forwarding"
        );
        eprintln!(
            "RS16_TRANSPORT_HOLD height={target} held_ms={} observer_pid={} admitted_rows={} audit_lines={}",
            held_for.as_millis(),
            original[4].0,
            evidence.admitted_rows,
            evidence.audit_lines.len()
        );
        Ok(())
    })();
    rt.block_on(network.shutdown());
    let closure = rs16_hold::clean_exits(&network, &rt, &mut exits, &[1; 5]);
    result.and(closure)
}

/// The shared native verifier supplies authority; these helpers retain bounded
/// diagnostic source reads and actual process/ledger observations only.
#[cfg(unix)]
mod rs16_hold {
    use super::*;
    use iroha_core::sumeragi::certified_chain::{CertifiedBlock, CertifiedPrefix};
    use iroha_model_base::peer::PeerId;
    use iroha_primitives::numeric::Quantity;
    use std::{
        collections::{BTreeMap, BTreeSet},
        fs::{self, File},
        io::Read,
        num::NonZeroU64,
        path::Path,
    };

    pub fn exact_processes(network: &Network, rt: &Runtime) -> Result<Vec<(u32, usize)>> {
        network
            .all_peers()
            .map(|peer| rs16_threshold_evidence::process_run(network, peer, rt))
            .collect()
    }

    pub fn observer_held(peer: &NetworkPeer, height: u64, deadline: Instant) -> Result<()> {
        let status = peer
            .client()
            .with_request_deadline(deadline)?
            .client()
            .get_sumeragi_status()?;
        ensure!(
            !status.is_signing() && !status.is_halted() && status.applied_height == height,
            "observer must remain nonvoting, healthy and unapplied at held height: {status:?}"
        );
        Ok(())
    }

    pub fn wait_applied(
        network: &Network,
        height: u64,
        deadline: Instant,
        observer: bool,
    ) -> Result<()> {
        let peers = network
            .validators()
            .iter()
            .chain(network.observers().iter().filter(|_| observer))
            .collect::<Vec<_>>();
        wait_applied_on(network, &peers, height, deadline)
    }

    pub fn wait_applied_on(
        network: &Network,
        peers: &[&NetworkPeer],
        height: u64,
        deadline: Instant,
    ) -> Result<()> {
        ensure!(!peers.is_empty(), "at least one receiver is required");
        loop {
            ensure!(
                Instant::now() < deadline,
                "original transport deadline elapsed at {height}"
            );
            let mut ready = true;
            for &peer in peers {
                let status = peer
                    .client()
                    .with_request_deadline(deadline)?
                    .client()
                    .get_sumeragi_status()?;
                ensure!(
                    !status.is_halted() && status.applied_height <= height,
                    "peer halted or applied unrequested work: {status:?}"
                );
                ensure!(
                    status.is_signing() == network.validators().contains(peer),
                    "observer/voter signing role changed: {status:?}"
                );
                ready &= status.committed_height >= height && status.applied_height == height;
            }
            if ready {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn balances(
        network: &Network,
        ids: &[AssetId; 2],
        deadline: Instant,
    ) -> Result<[Quantity; 2]> {
        let mut original = None;
        for peer in network.validators() {
            let mut rows = BTreeMap::new();
            let client = peer.client().with_request_deadline(deadline)?;
            for id in ids {
                let asset = client
                    .client()
                    .query_single(FindAssetById::new(id.clone()))?;
                ensure!(asset.id() == id, "fee balance returned a different asset");
                ensure!(
                    rows.insert(asset.id().clone(), asset.value().clone())
                        .is_none(),
                    "duplicate asset row"
                );
            }
            let values = [
                rows.get(&ids[0])
                    .cloned()
                    .ok_or_else(|| eyre!("funded signer bucket missing"))?,
                rows.get(&ids[1])
                    .cloned()
                    .ok_or_else(|| eyre!("funded fee sink bucket missing"))?,
            ];
            if let Some(before) = &original {
                ensure!(before == &values, "validator paid ledgers disagree");
            }
            original = Some(values);
        }
        original.ok_or_else(|| eyre!("validator ledger observations absent"))
    }

    /// Observe the actual fee-asset supply on every validator within the original deadline.
    pub fn supply(
        network: &Network,
        id: &AssetDefinitionId,
        deadline: Instant,
    ) -> Result<Quantity> {
        let mut original = None;
        for peer in network.validators() {
            let definition = peer
                .client()
                .with_request_deadline(deadline)?
                .client()
                .query_single(FindAssetDefinitionById::new(id.clone()))?;
            ensure!(
                definition.id() == id,
                "fee supply returned a different asset"
            );
            let value = definition.total_quantity();
            if let Some(previous) = &original {
                ensure!(previous == value, "validator fee supplies disagree");
            }
            original = Some(value.clone());
        }
        original.ok_or_else(|| eyre!("validator fee supply observations absent"))
    }

    /// Independently configured signed genesis, shared by reads from different peers.
    /// Each endpoint still supplies its own complete height-one and successor proofs.
    pub(super) struct FinalityAnchor {
        genesis_wire: Vec<u8>,
        network_id: NetworkId,
        root_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    }

    impl FinalityAnchor {
        pub(super) fn new(genesis: &iroha_data_model::block::SignedBlock) -> Result<Self> {
            Ok(Self {
                root_scope: iroha_genesis::signed_genesis_consensus_metadata(genesis)?
                    .sumeragi_context
                    .root_scope,
                genesis_wire: genesis.canonical_resultless_proposal()?.encode_wire()?,
                network_id: NetworkId::from_genesis_hash(genesis.hash()),
            })
        }
    }

    pub fn certified_at(
        network: &Network,
        peer: &NetworkPeer,
        height: u64,
        deadline: Instant,
    ) -> Result<CertifiedBlock> {
        let anchor = FinalityAnchor::new(&network.genesis().0)?;
        certified_at_with_anchor(network, peer, height, deadline, &anchor)
    }

    pub(super) fn certified_at_with_anchor(
        network: &Network,
        peer: &NetworkPeer,
        height: u64,
        deadline: Instant,
        anchor: &FinalityAnchor,
    ) -> Result<CertifiedBlock> {
        ensure!(
            (2..=4_096).contains(&height),
            "non-genesis bounded prefix required"
        );
        let client = peer.client().with_request_deadline(deadline)?;
        let root_scope = anchor.root_scope;
        let budget = iroha_core::state::AllocationBudget::new(32 * 1024 * 1024);
        let mut prefix = None;
        let mut target = None;
        for at in 1..=height {
            ensure!(
                Instant::now() < deadline,
                "native prefix verification deadline elapsed"
            );
            let proof = client
                .client()
                .get_sumeragi_finality_proof(NonZeroU64::new(at).unwrap(), root_scope)?;
            ensure!(
                proof.height() == at,
                "finality source substituted requested height"
            );
            // The SDK read already called decode_checked for this exact height and scope.
            // Native prefix admission below independently authenticates the complete chain.
            let block = iroha_data_model::block::decode_framed_signed_block(&proof.block_wire)?;
            let block = iroha_data_model::block::SharedSignedBlock::try_new(block, &budget)
                .map_err(|(_, error)| error)?;
            if at == 1 {
                ensure!(
                    block.canonical_resultless_proposal()?.encode_wire()? == anchor.genesis_wire,
                    "finality source replaced independently signed genesis"
                );
                prefix = Some(CertifiedPrefix::new(
                    &network.chain_id(),
                    anchor.network_id,
                    block,
                )?);
            } else {
                target = Some(prefix.as_mut().unwrap().push(block)?.into_parts().0);
            }
        }
        ensure!(
            Instant::now() < deadline,
            "native prefix verification deadline elapsed"
        );
        let target = target.ok_or_else(|| eyre!("nonempty certified successor absent"))?;
        let committee = &target.committed().commitment().schedule.current.committee;
        ensure!(
            committee.len() == network.validators().len()
                && (4..=31).contains(&committee.len())
                && (committee.len() - 1) % 3 == 0
                && committee
                    .iter()
                    .map(|seat| seat.validator.clone())
                    .collect::<BTreeSet<_>>()
                    == network
                        .validators()
                        .iter()
                        .map(NetworkPeer::id)
                        .collect::<BTreeSet<_>>()
                && target.commit_qc().is_some_and(
                    |qc| qc.signers.count_ones() == committee.len() - (committee.len() - 1) / 3
                ),
            "finality must use the original signed committee and exact quorum"
        );
        ensure!(
            Instant::now() < deadline,
            "certified committee observation exceeded its original deadline"
        );
        Ok(target)
    }

    #[cfg(unix)]
    fn transport_log_prefix(path: &Path) -> Result<Vec<u8>> {
        use std::os::unix::fs::MetadataExt as _;
        let before = fs::symlink_metadata(path)?;
        ensure!(
            before.is_file()
                && !before.file_type().is_symlink()
                && before.len() <= 64 * 1024 * 1024,
            "invalid bounded process log source"
        );
        let mut file = File::open(path)?;
        let opened = file.metadata()?;
        ensure!(
            before.dev() == opened.dev() && before.ino() == opened.ino(),
            "process log source replaced"
        );
        let mut bytes = Vec::new();
        Read::by_ref(&mut file)
            .take(before.len())
            .read_to_end(&mut bytes)?;
        let current = fs::symlink_metadata(path)?;
        ensure!(
            bytes.len() as u64 == before.len()
                && file.metadata()?.len() >= before.len()
                && current.dev() == before.dev()
                && current.ino() == before.ino(),
            "process log source changed"
        );
        if let Some(end) = bytes.iter().rposition(|byte| *byte == b'\n') {
            bytes.truncate(end + 1);
        } else {
            bytes.clear();
        }
        Ok(bytes)
    }

    pub(super) struct TransportRoster {
        keys: BTreeMap<PeerId, String>,
        allowed: std::sync::Arc<BTreeSet<String>>,
    }

    impl TransportRoster {
        pub(super) fn from_peers(peers: impl Iterator<Item = PeerId>) -> Result<Self> {
            let keys = peers
                .map(|id| -> Result<_> {
                    let key =
                        hex::encode(iroha_core::sumeragi::schedule::consensus_key(&id)?.as_bytes());
                    Ok((id, key))
                })
                .collect::<Result<BTreeMap<_, _>>>()?;
            let allowed = std::sync::Arc::new(keys.values().cloned().collect());
            Ok(Self { keys, allowed })
        }
    }

    pub(super) fn expected_transport(
        roster: &TransportRoster,
        id: &PeerId,
        pid: u32,
        certified: &CertifiedBlock,
    ) -> Result<transport_evidence::Expected> {
        let committed = certified.committed();
        let header = committed
            .header()
            .ok_or_else(|| eyre!("non-genesis native header missing"))?;
        let current = &committed.commitment().schedule.current;
        let author = current
            .committee
            .get(usize::try_from(header.proposer)?)
            .ok_or_else(|| eyre!("certified proposer missing"))?;
        let layout = current.da_layout;
        let shape = layout.shape(u64::from(header.payload_len))?;
        let local = roster
            .keys
            .get(id)
            .ok_or_else(|| eyre!("receiver missing from fixture roster"))?;
        Ok(transport_evidence::Expected {
            process_id: pid,
            instance: header.instance.to_string(),
            height: header.height,
            block: committed.core_hash().to_string(),
            result: committed.result().to_string(),
            availability: header.availability_digest.to_string(),
            payload: header.payload_hash.to_string(),
            bytes: u64::from(header.payload_len),
            epoch: header.epoch.epoch,
            context: header.epoch.context.to_string(),
            proposer: u64::from(header.proposer),
            local_is_author: &author.validator == id,
            local: local.clone(),
            peers: std::sync::Arc::clone(&roster.allowed),
            k: usize::from(layout.data_shards),
            width: usize::from(layout.data_shards) + usize::from(layout.parity_shards),
            stripes: shape.stripe_count(),
        })
    }

    /// Bind the current run to the peer's two actual log paths without inspecting
    /// another daemon's diagnostics or reading this log just to obtain its run.
    pub(super) fn current_log_source(
        network: &Network,
        peer: &NetworkPeer,
    ) -> Result<(usize, std::path::PathBuf)> {
        let live = peer
            .live_log_run()
            .ok_or_else(|| eyre!("peer {} lacks its live log run", peer.mnemonic()))?;
        let path = peer
            .latest_stdout_log_path()
            .ok_or_else(|| eyre!("peer stdout source absent"))?;
        let stderr = peer
            .latest_stderr_log_path()
            .ok_or_else(|| eyre!("peer stderr source absent"))?;
        let run = transport_evidence::current_run_log(
            &network.env_dir().join(peer.mnemonic()),
            Some(live),
            &path,
            &stderr,
        )?;
        ensure!(
            peer.live_log_run() == Some(run),
            "peer log run changed during selection"
        );
        Ok((run, path))
    }

    pub(super) fn current_transport_log(
        network: &Network,
        peer: &NetworkPeer,
    ) -> Result<(usize, Vec<u8>)> {
        let (run, path) = current_log_source(network, peer)?;
        let bytes = transport_log_prefix(&path)?;
        ensure!(
            peer.live_log_run() == Some(run),
            "peer log run changed during read"
        );
        Ok((run, bytes))
    }

    pub fn verify_peer_rows(
        network: &Network,
        rt: &Runtime,
        roster: &TransportRoster,
        peer: &NetworkPeer,
        process: (u32, usize),
        certified: &CertifiedBlock,
        deadline: Instant,
    ) -> Result<transport_evidence::Verified> {
        ensure!(
            Instant::now() < deadline,
            "transport evidence deadline elapsed"
        );
        ensure!(
            rt.block_on(peer.process_id()) == Some(process.0),
            "receiver PID changed before audit"
        );
        let expected = expected_transport(roster, &peer.id(), process.0, certified)?;
        let (run, log) = current_transport_log(network, peer)?;
        ensure!(run == process.1, "receiver run changed before audit");
        let verified = transport_evidence::verify(&log, &expected)?;
        ensure!(
            expected.local_is_author
                || verified.admitted_rows
                    >= expected
                        .k
                        .checked_mul(expected.stripes)
                        .ok_or_else(|| eyre!("RS16 geometry overflow"))?,
            "receiver lacks actual signed row custody"
        );
        ensure!(
            Instant::now() < deadline,
            "transport evidence deadline elapsed"
        );
        ensure!(
            rt.block_on(peer.process_id()) == Some(process.0)
                && peer.live_log_run() == Some(process.1),
            "receiver process changed during audit"
        );
        ensure!(
            Instant::now() < deadline,
            "transport evidence deadline elapsed for {}",
            peer.mnemonic()
        );
        Ok(verified)
    }

    #[test]
    fn shared_genesis_and_roster_bind_each_peer_to_its_own_signed_evidence() -> Result<()> {
        use iroha_data_model::block::{SharedSignedBlock, decode_framed_signed_block};
        use iroha_model_base::chain::ChainId;
        iroha_genesis::init_instruction_registry();
        let root =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/core/first_release_history");
        let budget = iroha_core::state::AllocationBudget::new(32 * 1024 * 1024);
        let block = |height| -> Result<SharedSignedBlock> {
            let block =
                decode_framed_signed_block(&fs::read(root.join(format!("block-{height}.wire")))?)?;
            SharedSignedBlock::try_new(block, &budget).map_err(|(_, error)| eyre!(error))
        };
        let genesis = block(1)?;
        let anchor = FinalityAnchor::new(&genesis)?;
        assert_eq!(
            anchor.network_id,
            NetworkId::from_genesis_hash(genesis.hash())
        );
        assert_eq!(
            anchor.genesis_wire,
            genesis.canonical_resultless_proposal()?.encode_wire()?
        );
        let next = block(2)?;
        assert_ne!(
            anchor.genesis_wire,
            next.canonical_resultless_proposal()?.encode_wire()?
        );
        let mut prefix = CertifiedPrefix::new(
            &ChainId::from("sumeragi-node-test"),
            anchor.network_id,
            genesis,
        )?;
        let certified = prefix.push(next)?.into_parts().0;
        let committee = &certified
            .committed()
            .commitment()
            .schedule
            .current
            .committee;
        let roster =
            TransportRoster::from_peers(committee.iter().map(|seat| seat.validator.clone()))?;
        let author = usize::try_from(certified.committed().header().unwrap().proposer)?;
        let first = expected_transport(&roster, &committee[author].validator, 17, &certified)?;
        let second = expected_transport(
            &roster,
            &committee[(author + 1) % committee.len()].validator,
            23,
            &certified,
        )?;
        assert!(std::sync::Arc::ptr_eq(&first.peers, &second.peers));
        assert!(first.local_is_author && !second.local_is_author);
        assert_ne!(first.local, second.local);
        assert_eq!((first.process_id, second.process_id), (17, 23));
        let foreign = PeerId::new(iroha_test_samples::ALICE_KEYPAIR.public_key().clone());
        assert!(expected_transport(&roster, &foreign, 17, &certified).is_err());
        Ok(())
    }

    pub fn clean_exits(
        network: &Network,
        rt: &Runtime,
        exits: &mut [broadcast::Receiver<PeerLifecycleEvent>],
        runs: &[usize],
    ) -> Result<()> {
        let total = checked_exits(network, rt, exits, runs)?;
        eprintln!("RS16_TRANSPORT_HOLD_CLEAN_EXITS {total}");
        Ok(())
    }
}

fn checked_exits(
    network: &Network,
    rt: &Runtime,
    exits: &mut [broadcast::Receiver<PeerLifecycleEvent>],
    runs: &[usize],
) -> Result<usize> {
    use eyre::WrapErr as _;
    ensure!(
        exits.len() == runs.len() && network.all_peers().count() == runs.len(),
        "each run must have an owned peer event stream"
    );
    let mut total = 0;
    for ((peer, events), &expected) in network.all_peers().zip(exits).zip(runs) {
        ensure!(
            !peer.is_running() && rt.block_on(peer.process_id()).is_none(),
            "process survived cleanup"
        );
        total += check_boot_events(events, expected)
            .wrap_err_with(|| format!("peer {} lacks its exact clean exits", peer.mnemonic()))?;
    }
    ensure!(
        total == runs.iter().sum::<usize>(),
        "clean process closure omitted a boot"
    );
    Ok(total)
}

/// The subscription starts on the first running boot. Every later spawn must
/// follow a clean exit and have a clean exit of its own.
fn check_boot_events(
    events: &mut broadcast::Receiver<PeerLifecycleEvent>,
    expected: usize,
) -> Result<usize> {
    let mut running = true;
    let mut terminated = 0;
    for _ in 0..256 {
        match events.try_recv() {
            Ok(PeerLifecycleEvent::Terminated { status }) => {
                ensure!(running, "duplicate peer termination");
                ensure!(status.success(), "peer exited unsuccessfully: {status:?}");
                running = false;
                terminated += 1;
            }
            Ok(PeerLifecycleEvent::Killed) => bail!("peer was forcibly killed"),
            Ok(PeerLifecycleEvent::Spawned) => {
                ensure!(!running, "unexpected peer replacement");
                running = true;
            }
            Ok(_) => {}
            Err(broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed) => {
                ensure!(
                    !running && terminated == expected,
                    "expected {expected} exits, received {terminated}"
                );
                return Ok(terminated);
            }
            Err(broadcast::error::TryRecvError::Lagged(_)) => bail!("lost lifecycle custody"),
        }
    }
    bail!("peer lifecycle stream exceeded bounded test work")
}
