//! Delay a verified paid invocation at one real nonvoting observer.
//! Public contract reads can route to validators. Check each original store separately.

use std::{
    collections::BTreeSet,
    num::NonZeroUsize,
    sync::Arc,
    time::{Duration, Instant},
};

use eyre::{Result, ensure, eyre};
use integration_tests::sandbox::{self, SerializedNetwork};
use iroha_core::{
    state::{StorageReadOnly as _, WorldReadOnly},
    sumeragi::{
        certified_chain::CertifiedChain,
        node::replay_check::{ReplayCheckInputs, check_replay},
    },
};
use iroha_crypto::Hash;
use iroha_data_model::{
    asset::AssetId,
    block::consensus::NexusFeeSettlementV1,
    smart_contract::ContractArtifactId,
    transaction::{Executable, TransactionEntrypoint},
};
use iroha_model_base::peer::PeerId;
use iroha_primitives::numeric::Quantity;
use iroha_test_network::{
    NetworkPeer, ObserverP2pBootstrap, ObserverSlowReaderRelayConfig, read_on_dedicated_thread,
};
use iroha_test_samples::{ALICE_ID, BOB_ID};

use super::super::{
    Action, ExpectedCall, Money, Paid, contract_state_values, contracts, deploy_driver, money,
    paid_builder, paid_call, proved_driver, stop_peers,
};
use super::retained_state;

#[test]
fn verified_tick_reaches_delayed_observer() -> Result<()> {
    crate::threshold_escrow::run_escrow_test(
        stringify!(verified_tick_reaches_delayed_observer),
        run_delayed_observer,
    )
}

async fn run_delayed_observer(context: &str) -> Result<()> {
    let builder = paid_builder(Action::Release)?
        .with_base_seed(context)
        .with_observer_p2p_bootstrap(ObserverP2pBootstrap::new(1)?)?
        .with_observer_slow_reader_relays(ObserverSlowReaderRelayConfig::new(
            1024,
            Duration::from_millis(1),
        )?)?;
    let network = sandbox::start_network_async_or_skip(builder, context)
        .await?
        .ok_or_else(|| eyre!("required delayed observer network unavailable"))?;
    let result = Box::pin(exercise(&network)).await;
    network.shutdown_and_release().await;
    result
}

async fn processes(network: &SerializedNetwork) -> Result<Vec<(u32, usize)>> {
    let mut original = Vec::new();
    for peer in network.all_peers() {
        let pid = peer
            .process_id()
            .await
            .ok_or_else(|| eyre!("peer exited"))?;
        let run = peer
            .live_log_run()
            .ok_or_else(|| eyre!("missing log run"))?;
        ensure!(peer.process_id().await == Some(pid));
        original.push((pid, run));
    }
    ensure!(original.iter().map(|r| r.0).collect::<BTreeSet<_>>().len() == 5);
    Ok(original)
}

/// During a hold even a transient advance is a failure. On initial acquisition and
/// release, wait for this process's applied status, which can trail durable height.
async fn observer_at(peer: &NetworkPeer, height: u64, deadline: Instant, wait: bool) -> Result<()> {
    let client = peer.client().with_request_deadline(deadline)?;
    read_on_dedicated_thread(move || {
        loop {
            ensure!(Instant::now() < deadline, "observer deadline elapsed");
            let status = client.client().get_sumeragi_status()?;
            ensure!(
                status.abstaining
                    && status.signer.is_none()
                    && !status.unanchored
                    && !status.is_halted()
                    && status.committed_height <= height
                    && status.applied_height <= height,
                "observer advanced unexpectedly, halted or signed"
            );
            if status.committed_height == height && status.applied_height == height {
                return Ok(());
            }
            ensure!(wait, "held observer left the authenticated predecessor");
            std::thread::sleep(Duration::from_millis(20));
        }
    })
    .await
}

struct Transition {
    init: Paid,
    tick: Paid,
    image: Hash,
    before: Money,
    after: Money,
}

async fn exercise(network: &SerializedNetwork) -> Result<()> {
    ensure!(
        network.validators().len() == 4
            && network.observers().len() == 1
            && network.all_peers().count() == 5
            && network.topology_entries().len() == 4
    );
    let observer = &network.observers()[0];
    let original = processes(network).await?;
    let driver = read_on_dedicated_thread(proved_driver).await?;
    let address = deploy_driver(network, &driver).await?;
    let init = paid_call(
        network,
        &address,
        &driver,
        "hajimari",
        None,
        ExpectedCall::Applied,
        "DELAYED",
    )
    .await?;
    let budget = Duration::from_secs(60);
    observer_at(observer, init.height, Instant::now() + budget, true).await?;
    let before = money(network, &init.receipt.fee_asset_id).await?;
    let relay = || {
        network
            .observer_slow_reader_relay_stats_for(&observer.id())
            .ok_or_else(|| eyre!("missing observer relay"))
    };
    let connected = relay()?;
    ensure!(
        connected.accepted_connections > 0
            && connected.upstream_connections > 0
            && connected.delayed_reads > 0
            && connected.forwarded_to_observers_bytes > 0
    );
    // One deadline covers quiescence, submission, voting, hold and live recovery.
    // The guard drains in-flight writes before acknowledging and resumes on Drop.
    let deadline = Instant::now() + budget;
    let (tick, after, elapsed, held, resumed) = tokio::time::timeout_at(deadline.into(), async {
        let pause = network
            .pause_observer_slow_reader_relays()
            .await
            .ok_or_else(|| eyre!("missing pause"))?;
        let held = relay()?.forwarded_to_observers_bytes;
        let tick = paid_call(
            network,
            &address,
            &driver,
            "tick",
            None,
            ExpectedCall::Applied,
            "DELAYED",
        )
        .await?;
        ensure!(init.height.checked_add(1) == Some(tick.height) && init.hash != tick.hash);
        let http = integration_tests::http::client();
        for peer in network.validators() {
            let state =
                contract_state_values(&http, &peer.client(), &address, &["pending"]).await?;
            ensure!(state["pending"].as_str() == Some("1"));
        }
        let after = money(network, &init.receipt.fee_asset_id).await?;
        // Exclude submission and validator settlement from the observed hold.
        let start = Instant::now();
        let until = start + Duration::from_secs(1);
        ensure!(until < deadline, "no time left to observe the hold");
        loop {
            observer_at(observer, init.height, deadline, false).await?;
            ensure!(relay()?.forwarded_to_observers_bytes == held);
            if Instant::now() >= until {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        ensure!(processes(network).await? == original);
        let elapsed = start.elapsed().as_millis();
        drop(pause);
        observer_at(observer, tick.height, deadline, true).await?;
        let resumed = relay()?.forwarded_to_observers_bytes;
        ensure!(
            resumed > held && processes(network).await? == original && Instant::now() < deadline
        );
        Ok::<_, eyre::Report>((tick, after, elapsed, held, resumed))
    })
    .await??;
    stop_peers(network).await?;
    ensure!(
        before.payer.checked_sub(&after.payer)? == tick.receipt.fee_amount
            && before.supply.checked_sub(&after.supply)? == tick.receipt.fee_amount
            && before.sink == after.sink
            && init.receipt.fee_asset_id == tick.receipt.fee_asset_id
    );
    let transition = Arc::new(Transition {
        init,
        tick,
        before,
        after,
        image: Hash::new(&driver),
    });
    let (block, context) = audit_stores(network, &transition).await?;
    let observer_id = Hash::new(observer.id().to_string().as_bytes());
    eprintln!(
        "DELAYED_TICK image={} init={} tx={} baseline={} height={} block={block} context={context} observer={observer_id} observer_pid={} held_ms={elapsed} held_bytes={held} resumed_bytes={resumed} pending=2,1 validators=4 observers=1 exits=5",
        transition.image,
        transition.init.hash,
        transition.tick.hash,
        transition.init.height,
        transition.tick.height,
        original[4].0
    );
    Ok(())
}

async fn audit_stores(network: &SerializedNetwork, run: &Arc<Transition>) -> Result<(Hash, Hash)> {
    let voters = network
        .validators()
        .iter()
        .map(NetworkPeer::id)
        .collect::<BTreeSet<_>>();
    ensure!(voters.len() == 4 && !voters.contains(&network.observers()[0].id()));
    let mut stores = BTreeSet::new();
    let mut agreed = None;
    for peer in network.all_peers() {
        let (config, sora) = peer
            .latest_start_config()
            .ok_or_else(|| eyre!("missing start config"))?;
        ensure!(!sora && !peer.is_running());
        let store = peer.kura_store_dir();
        ensure!(stores.insert(store.canonicalize()?));
        let voters = voters.clone();
        let genesis = network.genesis();
        let anchor = Hash::from(genesis.0.hash());
        let chain = network.chain_id();
        let observation = Arc::clone(run);
        let id = read_on_dedicated_thread(move || {
            let inputs = retained_state::replay_inputs(
                &config,
                &store,
                &genesis,
                &chain,
                &voters,
                observation.tick.height,
            )?;
            reconcile(inputs, &observation, &voters)
        })
        .await?;
        if let Some(previous) = agreed {
            ensure!(id == previous, "certified execution differs across stores");
        }
        agreed = Some(id);
        let (block, context) = id;
        let role = if network.validators().contains(peer) {
            "validator"
        } else {
            "observer"
        };
        let peer = Hash::new(peer.id().to_string().as_bytes());
        eprintln!(
            "DELAYED_STORE genesis={anchor} peer={peer} role={role} tx={} block={block} context={context} fee={} pending=2,1",
            run.tick.hash, run.tick.receipt.fee_amount
        );
    }
    agreed.ok_or_else(|| eyre!("no retained blocks"))
}

#[inline(never)]
fn reconcile(
    inputs: ReplayCheckInputs,
    run: &Transition,
    voters: &BTreeSet<PeerId>,
) -> Result<(Hash, Hash)> {
    let state = Arc::clone(&inputs.state);
    let mut before = None;
    let mut after = None;
    let report = check_replay(inputs, &mut |height, _| {
        if height == run.init.height {
            before = Some(Box::new(state.world_view()));
        } else if height == run.tick.height {
            after = Some(Box::new(state.world_view()));
        }
    })?;
    retained_state::require_complete_replay(
        &report,
        u64::try_from(state.committed_height())?,
        run.tick.height,
    )?;
    let prior = before.ok_or_else(|| eyre!("missing predecessor"))?;
    let applied = after.ok_or_else(|| eyre!("missing applied state"))?;
    let view = state.try_view_once()?;
    let chain = CertifiedChain::new(&view)?;
    let mut identity = None;
    for (paid, method, rank, expected, world) in [
        (&run.init, "hajimari", "2", &run.before, prior.as_ref()),
        (&run.tick, "tick", "1", &run.after, applied.as_ref()),
    ] {
        let height = paid.height;
        let certified = chain.certified(height)?;
        let committee = &certified
            .committed()
            .commitment()
            .schedule
            .current
            .committee;
        ensure!(
            committee.len() == voters.len()
                && committee
                    .iter()
                    .map(|seat| seat.validator.clone())
                    .collect::<BTreeSet<_>>()
                    == *voters
                && certified
                    .commit_qc()
                    .is_some_and(|qc| qc.signers.count_ones() == 3),
            "paid call at {height} requires the original four validators and exact quorum"
        );
        let block = state
            .block_by_height(NonZeroUsize::try_from(usize::try_from(height)?)?)
            .map_err(|e| eyre!("retained block read: {e:?}"))?
            .ok_or_else(|| eyre!("missing block"))?;
        ensure!(
            block.hash() == certified.committed().block_hash()
                && block.network_entrypoint_count() == 1
        );
        let input = block
            .network_entrypoint_at(0)
            .ok_or_else(|| eyre!("missing input"))?;
        let TransactionEntrypoint::External(tx) = input else {
            return Err(eyre!("unsigned input"));
        };
        tx.verify_signature().map_err(|e| eyre!("signature: {e}"))?;
        ensure!(
            Hash::from(input.hash()) == paid.hash
                && tx.authority() == &*ALICE_ID
                && tx.network_id() == Some(state.network_id_ref())
        );
        let Executable::ContractCall(call) = tx.instructions() else {
            return Err(eyre!("expected contract"));
        };
        ensure!(
            call.entrypoint == method
                && call.contract_address == run.tick.address
                && call.contract_address == paid.address
        );
        let code =
            ContractArtifactId::for_address(&call.contract_address, call.expected_code_hash)?;
        ensure!(
            world.contract_instances().get(&call.contract_address)
                == Some(&call.expected_code_hash)
                && world
                    .contract_code()
                    .get(&code)
                    .is_some_and(|bytes| Hash::new(bytes) == run.image)
        );
        let (_, output) = block
            .network_execution_output_at(0)
            .ok_or_else(|| eyre!("missing result"))?;
        ensure!(
            output.result().as_ref().is_ok()
                && output.result().nexus_fee_receipt() == Some(&paid.receipt)
                && matches!(paid.receipt.settlement, NexusFeeSettlementV1::Burn)
        );
        paid.receipt
            .validate_for_network_input(input, height)
            .map_err(|e| eyre!("invalid receipt: {e}"))?;
        let [limit] = tx.fee_payment_intent().charge_limits() else {
            return Err(eyre!("missing signed limit"));
        };
        ensure!(
            limit.max_amount == Quantity::from(501_u32)
                && tx
                    .fee_payment_intent()
                    .gas_limit()
                    .map(std::num::NonZeroU64::get)
                    == Some(contracts::CONTRACT_STATE_PROBE_GAS_LIMIT)
        );
        verify_state(world, paid, rank, expected)?;
        identity = Some((
            Hash::from(block.hash()),
            Hash::from(certified.committed().id().0),
        ));
    }
    identity.ok_or_else(|| eyre!("missing certified execution"))
}

fn verify_state(world: &impl WorldReadOnly, paid: &Paid, rank: &str, money: &Money) -> Result<()> {
    use ivm::state_value::{
        StateValueAtomV1, decode_canonical_state_value_record_v1,
        state_value_schema_for_embedded_type_v1, state_value_schema_hash_v1,
    };
    let asset = &paid.receipt.fee_asset_id;
    for (owner, amount) in [(&*ALICE_ID, &money.payer), (&*BOB_ID, &money.sink)] {
        ensure!(
            world
                .assets()
                .get(&AssetId::of(asset.clone(), owner.clone()))
                .is_some_and(|v| &v.0 == amount)
        );
    }
    ensure!(
        world
            .asset_definitions()
            .get(asset)
            .is_some_and(|d| d.total_quantity() == &money.supply)
    );
    let scope = Hash::new(paid.address.to_string().as_bytes());
    let key = format!("sc/{}/pending", hex::encode(scope.as_ref()));
    let record = decode_canonical_state_value_record_v1(
        world
            .smart_contract_state()
            .get(key.as_str())
            .ok_or_else(|| eyre!("missing pending"))?,
    )?;
    let schema = state_value_schema_for_embedded_type_v1(&ivm::EmbeddedStateType::Int)
        .ok_or_else(|| eyre!("missing int schema"))?;
    let _flags = norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    ensure!(record.schema_hash == state_value_schema_hash_v1(&norito::to_bytes(&schema)?));
    let [StateValueAtomV1::Pointer(ptr)] = record.atoms.as_slice() else {
        return Err(eyre!("invalid rank"));
    };
    ensure!(ivm::numeric_tlv::decode_int_bytes(ptr)?.to_string() == rank);
    Ok(())
}
