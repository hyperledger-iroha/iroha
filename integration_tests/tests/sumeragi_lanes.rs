//! Lanes on real peers (`specs/sumeragi_lanes.md`): four validators run the global chain and a
//! fixed lane over P2P. A transaction routed to the lane is carried by a certified lane block,
//! merged by the global chain and committed on every peer, before and after the whole cluster
//! restarts. The certified lane frames on every peer's disk survive that restart unchanged.
use std::time::{Duration, Instant};

use eyre::{Result, bail};
use integration_tests::{
    sandbox::{self, SerializedNetwork},
    sync::sumeragi_statuses_applied_through_commit,
};
use iroha::data_model::{
    account::Account,
    isi::{Log, Register, SetParameter},
    parameter::{Parameter, system::SumeragiParameters},
    sumeragi_lanes::{
        SumeragiFixedLane, SumeragiLaneMember, SumeragiLanePolicy, SumeragiLaneRecord,
        SumeragiLaneRoute, SumeragiLaneStatus,
    },
};
use iroha_data_model::level::Level;
use iroha_genesis::GenesisTopologyEntry;
use iroha_model_base::topology::{DataSpaceId, LaneId};
use iroha_test_network::{Network, NetworkBuilder, NetworkPeer, init_instruction_registry};
use iroha_test_samples::gen_account_in;
use tokio::runtime::Runtime;

/// The long-running P2P lane soak (ignored by default).
#[path = "sumeragi_lanes_soak.rs"]
mod soak;

/// Independent native committees, stalled-lane isolation and retained-history restart.
#[path = "sumeragi_lanes_disjoint.rs"]
mod disjoint;

/// Certified lane frames on the disks of stopped validators.
#[path = "sumeragi_lanes_frames.rs"]
mod frames;

const TEST_NEXUS_LOCAL_STORAGE_BUDGET_BYTES: i64 = 1024 * 1024 * 1024;
const LANE: LaneId = LaneId::new(2);

/// Fixed lane 2 over the whole validator set; `Log` instructions route to it.
fn lane_policy(topology: &[GenesisTopologyEntry]) -> SumeragiLanePolicy {
    SumeragiLanePolicy {
        da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
        anchor_freshness: 64,
        max_merge_blocks: 16,
        stall_window: 10_000,
        lane_params: SumeragiParameters::default(),
        fixed: vec![SumeragiFixedLane {
            lane: LANE,
            dataspace: DataSpaceId::new(0),
            committee: {
                let mut committee = topology
                    .iter()
                    .map(|entry| SumeragiLaneMember {
                        peer: entry.peer.clone(),
                        pop: entry
                            .pop_bytes()
                            .expect("a well-formed PoP")
                            .expect("every validator provides a PoP"),
                    })
                    .collect::<Vec<_>>();
                committee.sort_by(|left, right| left.peer.cmp(&right.peer));
                committee
            },
        }],
        routes: vec![SumeragiLaneRoute {
            lane: LANE,
            account: None,
            instruction: Some("Log".to_owned()),
        }],
        autoscale: None,
    }
}

/// Keep the disposable network local, including every subsequent validator boot.
fn lane_network_builder() -> NetworkBuilder {
    NetworkBuilder::new()
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        .with_config_layer(|layer| {
            layer
                .write(
                    ["nexus", "storage", "local_budget_bytes"],
                    TEST_NEXUS_LOCAL_STORAGE_BUDGET_BYTES,
                )
                // These networks have no cross-chain duties or external RPC dependencies.
                .write(["sccp", "keeper", "enabled"], false);
        })
}

/// Fixed and elastic lifecycle fixtures isolate consensus from payer funding.
/// Disjoint paid recovery uses the original signed fee schedule instead.
fn zero_fee_lane_network_builder() -> NetworkBuilder {
    lane_network_builder().with_genesis_instruction(iroha_data_model::isi::SetParameter::new(
        iroha_data_model::parameter::Parameter::Custom({
            let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
            fees.fee_sink_account_id = iroha_test_samples::ALICE_ID.clone();
            fees.base_fee = ("0").parse().expect("explicit fixture fee quantity");
            fees.per_byte_fee = ("0").parse().expect("explicit fixture fee quantity");
            fees.per_instruction_fee = ("0").parse().expect("explicit fixture fee quantity");
            fees.per_gas_unit_fee = ("0").parse().expect("explicit fixture fee quantity");
            fees.into_custom_parameter()
                .expect("explicit signed fixture fee policy")
        }),
    ))
}

fn builder() -> NetworkBuilder {
    zero_fee_lane_network_builder().with_genesis_post_topology_isi_from(|topology| {
        vec![
            SetParameter::new(Parameter::Custom(
                lane_policy(topology).into_custom_parameter(),
            ))
            .into(),
        ]
    })
}

fn start(name: &str) -> Result<Option<(SerializedNetwork, Runtime)>> {
    init_instruction_registry();
    sandbox::start_network_blocking_or_skip(builder(), name)
}

/// Joining the harness alone cannot establish that this boot exited cleanly.
async fn stop_lane_peer(peer: &NetworkPeer) -> Result<()> {
    use eyre::{ensure, eyre};
    use iroha_test_network::PeerLifecycleEvent;

    let mut events = peer.events();
    let pid = peer
        .process_id()
        .await
        .filter(|_| peer.is_running())
        .ok_or_else(|| eyre!("seat {} already stopped", peer.id()))?;
    #[cfg(unix)]
    let broker = peer.disposable_broker_shutdown_evidence().await?;
    peer.shutdown().await;
    #[cfg(unix)]
    peer.verify_disposable_broker_shutdown(&broker, pid)?;

    let mut exited = false;
    loop {
        use tokio::sync::broadcast::error::TryRecvError;
        match events.try_recv() {
            Ok(PeerLifecycleEvent::Terminated { status }) => {
                ensure!(!exited && status.success(), "seat {pid} exit {status}");
                exited = true;
            }
            Ok(PeerLifecycleEvent::ServerStarted | PeerLifecycleEvent::BlockApplied { .. }) => {}
            Ok(PeerLifecycleEvent::Spawned | PeerLifecycleEvent::Killed) => {
                bail!("seat {pid} was replaced or killed");
            }
            Err(TryRecvError::Lagged(_)) => bail!("seat {pid} lost lifecycle events"),
            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
        }
    }
    ensure!(
        exited && !peer.is_running() && peer.process_id().await.is_none(),
        "seat {pid} lacks a clean shutdown"
    );
    Ok(())
}

/// A live process without a ready server has not finished replay. Bound this
/// wait with the network's startup deadline, without submitting recovery work.
async fn restart_peer(network: &Network, peer: &NetworkPeer) -> Result<()> {
    let layers: Vec<_> = network.config_layers_for_peer(peer).collect();
    tokio::time::timeout(
        network.peer_startup_timeout(),
        peer.start_checked(layers.iter(), None),
    )
    .await
    .map_err(|_| eyre::eyre!("peer {} timed out during restart", peer.id()))?
}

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

/// Query the fixed set of lane participants in parallel so a slow HTTP response
/// cannot use up the deadline before the other peers get a request. Preserve
/// peer order, including failures, for the all-peer check and diagnostics.
fn poll_lane_participants<P: Sync, T: Send>(
    peers: &[P],
    query: impl Fn(&P) -> Result<T> + Sync,
) -> Vec<Result<T>> {
    std::thread::scope(|scope| {
        let query = &query;
        let requests: Vec<_> = peers
            .iter()
            .map(|peer| scope.spawn(move || query(peer)))
            .collect();
        requests
            .into_iter()
            .map(|request| request.join().expect("lane status worker panicked"))
            .collect()
    })
}

#[test]
fn a_blocked_lane_probe_does_not_starve_later_peers() -> Result<()> {
    let (send, receive) = std::sync::mpsc::channel();
    let receive = std::sync::Mutex::new(receive);
    let observations = poll_lane_participants(&[0, 1, 2], |&peer| {
        match peer {
            0 => receive
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))?,
            1 => bail!("peer unavailable"),
            _ => send.send(())?,
        }
        Ok(peer)
    });
    let mut observations = observations.into_iter();
    assert_eq!(observations.next().unwrap()?, 0);
    assert_eq!(
        observations.next().unwrap().unwrap_err().to_string(),
        "peer unavailable"
    );
    assert_eq!(observations.next().unwrap()?, 2);
    assert!(observations.next().is_none());
    Ok(())
}

/// Lane startup follows applied global state. Committee-only peers also need
/// the activating block, even though they never vote on the global chain.
fn wait_for_applied(network: &Network, height: u64, deadline: Instant) -> Result<()> {
    let peers: Vec<_> = network
        .all_peers()
        .map(|peer| {
            (
                peer.id(),
                peer.client().client().with_request_deadline(deadline),
            )
        })
        .collect();
    loop {
        let statuses = poll_lane_participants(&peers, |(_, client)| client.get_sumeragi_status());
        if sumeragi_statuses_applied_through_commit(&statuses, height)? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            let observations: Vec<_> = peers
                .iter()
                .zip(statuses)
                .map(|((id, _), status)| match status {
                    Ok(status) => format!(
                        "{id}: committed {}, applied {}",
                        status.committed_height, status.applied_height
                    ),
                    Err(error) => format!("{id}: {error}"),
                })
                .collect();
            bail!("peers did not apply global height {height}: {observations:?}");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Every configured peer's view of lane 2; a stopped peer cannot disappear from a wait.
fn lane_statuses(network: &Network) -> Result<Vec<SumeragiLaneStatus>> {
    if network.peers().is_empty() {
        bail!("cannot establish lane progress without any configured peers");
    }
    network
        .peers()
        .iter()
        .map(|peer| {
            let lanes = peer.client().client().get_sumeragi_lanes()?;
            lanes
                .into_iter()
                .find(|status| status.record.lane == LANE)
                .ok_or_else(|| eyre::eyre!("peer {} has no lane {LANE}", peer.id()))
        })
        .collect()
}

/// Wait until every running peer runs its instance of lane 2 (member of the pinned committee).
fn wait_for_lane_instances(network: &Network, limit: Duration) -> Result<()> {
    let deadline = Instant::now() + limit;
    loop {
        if let Ok(statuses) = lane_statuses(network)
            && statuses.iter().all(|status| {
                status
                    .instance
                    .as_ref()
                    .is_some_and(|instance| instance.halted.is_none())
            })
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            bail!("not every peer runs lane {LANE} within {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Register a fresh account (a global-lane transaction) and wait for every peer.
fn register_account_everywhere(network: &Network) -> Result<()> {
    let (account, _) = gen_account_in("wonderland");
    let client = running_peer(network)?.client();
    let hash = client.submit(
        Register::account(Account::new(account)),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )?;
    // The submitting client may learn finality from a different peer. Anchor
    // this barrier to the registration itself, not a potentially stale tip.
    let deadline = Instant::now() + Duration::from_secs(60);
    let height = client
        .with_request_deadline(deadline)?
        .wait_for_transaction_applied_local(hash, iroha::client::TransactionWaitOptions::default())?
        .block_height
        .ok_or_else(|| eyre::eyre!("missing application height for setup registration {hash}"))?;
    // Local finality may consume most of the transaction wait. Give all
    // validators and committee-only peers the same sync budget as at startup.
    wait_for_applied(network, height, Instant::now() + network.sync_timeout())
}

/// A Global rescue can share a block with a merge that drops the same input.
/// Check the actual trailing input and the certified range of this incarnation.
fn require_merged_input(
    peer: &NetworkPeer,
    record: &iroha_data_model::sumeragi_lanes::SumeragiLaneRecord,
    hash: iroha_crypto::HashOf<iroha_data_model::transaction::SignedTransaction>,
) -> Result<()> {
    use std::num::NonZeroU64;

    use eyre::{ensure, eyre};
    use iroha_data_model::{block::ExternalExecutionContext, transaction::TransactionEntrypoint};

    let height = NonZeroU64::new(record.merged_at).ok_or_else(|| eyre!("no merge height"))?;
    let reader =
        iroha::blocking::AccountClient::from_client(peer.client().account_client().clone())?;
    let mut stream = reader.blocks().subscribe(height)?;
    let block = stream
        .recv(Some(Duration::from_secs(60)))?
        .ok_or_else(|| eyre!("missing merge carrier at {height}"))?;
    stream.close()?;
    ensure!(
        block.header().height() == height
            && record.dataspace == DataSpaceId::UNIVERSAL
            && block
                .lane_merge()
                .is_some_and(|section| section.merges.iter().any(|range| {
                    range.lane == record.lane
                        && range.incarnation == record.incarnation
                        && range.to == record.merged.height
                        && range.tip_hash == record.merged.block_hash
                        && range.tip_result == record.merged.result
                })),
        "merge carrier at {height} does not certify the observed frontier"
    );
    let mut found = false;
    for (index, input) in block.network_entrypoints().enumerate() {
        if !matches!(input, TransactionEntrypoint::External(tx) if tx.hash() == hash) {
            continue;
        }
        let expected = ExternalExecutionContext::new(input.hash(), record.lane, record.dataspace);
        ensure!(
            !found
                && block.network_entrypoint_count() - index <= block.merged_entrypoint_count()
                && block
                    .execution_context()
                    .and_then(|ctx| ctx.external.get(index))
                    == Some(&expected)
                && block
                    .network_output_at(u32::try_from(index)?)
                    .is_some_and(|(_, output)| output.result.0.is_ok()),
            "expected a single successful merged input at {height}"
        );
        found = true;
    }
    ensure!(
        found,
        "original input absent from merge carrier at {height}"
    );
    Ok(())
}

type InputHash = iroha_crypto::HashOf<iroha_data_model::transaction::SignedTransaction>;

/// One input merged from lane 2.
struct LaneWork {
    input: InputHash,
    /// Every peer's committed lane record, in peer order; each frontier covers `input`.
    records: Vec<SumeragiLaneRecord>,
}

impl LaneWork {
    /// The lowest merged lane height among the peers.
    fn merged(&self) -> u64 {
        let heights = self.records.iter().map(|record| record.merged.height);
        heights.min().unwrap_or_default()
    }
}

/// Submit a `Log` transaction (routed to lane 2) and wait until every peer merged the lane block
/// that carries it, beyond `merged`.
fn log_through_the_lane(network: &Network, message: &str, merged: u64) -> Result<LaneWork> {
    let source = running_peer(network)?;
    let input = source.client().submit(
        Log::new(Level::INFO, message.to_owned()),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )?;
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let statuses = lane_statuses(network)?;
        let frontiers = statuses
            .iter()
            .map(|status| status.record.merged.height)
            .collect::<Vec<_>>();
        // `source` is the first peer: its frontier ends the merge that carries the input.
        if frontiers
            .iter()
            .all(|height| *height > merged && *height >= frontiers[0])
        {
            require_merged_input(source, &statuses[0].record, input)?;
            let records = statuses.into_iter().map(|status| status.record).collect();
            return Ok(LaneWork { input, records });
        }
        if Instant::now() >= deadline {
            bail!("lane {LANE} did not merge past {merged}: frontiers {frontiers:?}");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn a_fixed_lane_carries_transactions_over_p2p_across_a_restart() -> Result<()> {
    let Some((network, rt)) = start(stringify!(
        a_fixed_lane_carries_transactions_over_p2p_across_a_restart
    ))?
    else {
        return Ok(());
    };
    let result = (|| -> Result<()> {
        wait_for_applied(&network, 1, Instant::now() + network.sync_timeout())?;
        // Genesis creates the lane, active from global height 3: two global transactions get
        // the global chain there, and every validator starts the lane.
        register_account_everywhere(&network)?;
        register_account_everywhere(&network)?;
        wait_for_lane_instances(&network, Duration::from_secs(60))?;
        let first = log_through_the_lane(&network, "through the lane", 0)?;
        // The whole cluster restarts: replay merges from the lane stores on disk, the lane
        // instances resume, and the lane keeps carrying transactions.
        let height = committed_height(&network)?;
        let before = frames::stop_and_inspect(&network, &rt, &first)?;
        for peer in network.peers() {
            rt.block_on(restart_peer(&network, peer))?;
        }
        wait_for_applied(&network, height, Instant::now() + Duration::from_secs(60))?;
        wait_for_lane_instances(&network, Duration::from_secs(60))?;
        let second = log_through_the_lane(
            &network,
            "through the lane after the restart",
            first.merged(),
        )?;
        let after = frames::stop_and_inspect(&network, &rt, &second)?;
        frames::require_restart_appended(&before, &after, second.input)
    })();
    rt.block_on(async { network.shutdown().await });
    result
}

#[test]
fn lane_policy_authors_canonical_members_from_permuted_topology() {
    let mut topology = (1..=4)
        .map(|seed| {
            let key = iroha_crypto::KeyPair::from_seed(
                vec![seed; 32],
                iroha_crypto::Algorithm::BlsNormal,
            );
            GenesisTopologyEntry::new(
                iroha_model_base::peer::PeerId::new(key.public_key().clone()),
                iroha_crypto::bls_normal_pop_prove(key.private_key()).unwrap(),
            )
        })
        .collect::<Vec<_>>();
    topology.sort_by(|left, right| left.peer.cmp(&right.peer));
    let expected = topology.clone();
    topology.reverse();
    let policy = lane_policy(&topology);
    policy.validate().unwrap();
    assert_eq!(policy.fixed[0].committee.len(), expected.len());
    for (actual, original) in policy.fixed[0].committee.iter().zip(&expected) {
        assert_eq!(actual.peer, original.peer);
        assert_eq!(actual.pop, original.pop_bytes().unwrap().unwrap());
    }
    assert_eq!(policy, lane_policy(&expected));
}
