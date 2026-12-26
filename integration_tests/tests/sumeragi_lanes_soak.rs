//! P2P lane soak (`specs/sumeragi_lanes.md`, `specs/sumeragi.md` §13.5), a module of the
//! `sumeragi_lanes` test crate: four validators run the global chain, a fixed lane and an
//! elastic lane over real P2P under sustained load while the test network shuts down and
//! restarts its own validators, one at a time. Before a planned stop the
//! submitters drain that peer only. They continue to feed the other three
//! without retrying any submitted transaction.
//!
//! Load: a dedicated account's `Log` transactions are routed to the fixed lane by an account
//! route; Alice's and a second-shard account's `Log` transactions take the default route, whose
//! utilization opens the elastic lane (autoscale), after which the second-shard account's
//! transactions are carried by it. Every submission waits for its `Applied` finality.
//!
//! Assertions: the global chain, the fixed lane's merged frontier and its merge height advance
//! in every check window; the elastic lane opens and carries merged blocks; at the end every
//! peer holds the same global block hashes and the same lane records. After the timed load
//! the test drives scale-in with fixed-lane work, restarts during closing, then reopens
//! the same elastic ID and requires a new certified frontier.
//!
//! The soak is `#[ignore]`d, so the default suite stays fast:
//! `IROHA_TEST_REQUIRE_NETWORK=1 cargo test --locked -p integration_tests --test sumeragi_lanes -- --ignored --exact soak::lanes_progress_merge_and_agree_under_load_and_restarts`.
//! Its length comes
//! from the test-only knob `SUMERAGI_LANES_SOAK_SECS` (default 300). With
//! `SUMERAGI_LANES_SOAK_OUT=<dir>` it also writes the run, passed or failed (a failed restart is
//! an exited lifetime), in the layout of `scripts/sumeragi_soak.py` (per-boot JSON node logs with
//! the driver's audit lines, the timeline of restarts, load and thresholds), so that
//! `python3 scripts/sumeragi_soak.py --analyze <dir>` computes O-AGR, O-SIGN, O-LIVE and O-PERF
//! from the timed phase's logs. The output directory must be new or empty. Only successful
//! retirement, recreation and replay publish the separate `lifecycle.json` required by analysis.

use std::{
    collections::BTreeMap,
    fs,
    num::NonZeroU64,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use eyre::{Result, WrapErr, bail, ensure, eyre};
use integration_tests::sandbox::{self, SerializedNetwork};
use iroha::data_model::{
    account::{Account, AccountId},
    block::BlockHeader,
    isi::{Log, Register, SetParameter},
    parameter::{Parameter, system::SumeragiParameters},
    sumeragi_lanes::{
        SumeragiFixedLane, SumeragiLaneAutoscale, SumeragiLaneMember, SumeragiLanePolicy,
        SumeragiLaneRecord, SumeragiLaneRoute,
    },
    transaction::{FeePaymentIntent, SignedTransaction},
};
use iroha_crypto::{Algorithm, HashOf, KeyPair};
use iroha_data_model::level::Level;
use iroha_genesis::GenesisTopologyEntry;
use iroha_model_base::topology::{DataSpaceId, LaneId};
use iroha_test_network::{Network, NetworkBuilder, NetworkPeer, init_instruction_registry};
use norito::json::{Map, Value};
use tokio::runtime::Runtime;

const FIXED_LANE: LaneId = LaneId::new(2);
const ELASTIC_LANE: LaneId = LaneId::new(16);
const DURATION_ENV: &str = "SUMERAGI_LANES_SOAK_SECS";
const OUT_ENV: &str = "SUMERAGI_LANES_SOAK_OUT";
const DEFAULT_DURATION: Duration = Duration::from_secs(300);
const MIN_DURATION: Duration = Duration::from_secs(120);
/// Every check window must show progress of the global chain and the fixed lane.
const CHECK_WINDOW: Duration = Duration::from_secs(45);
/// How long a stopped validator stays down before its restart.
const DOWNTIME: Duration = Duration::from_secs(8);
/// Filter that enables the driver's audit lines (the durable-record line is DEBUG).
const AUDIT_LOG_FILTER: &str = "info,iroha_core::sumeragi::driver::audit=debug";

/// Length of the soak from the test-only knob.
fn soak_duration() -> Result<Duration> {
    let duration = match std::env::var(DURATION_ENV) {
        Ok(raw) => Duration::from_secs(
            raw.trim()
                .parse::<u64>()
                .wrap_err_with(|| format!("{DURATION_ENV} must be whole seconds, got {raw:?}"))?,
        ),
        Err(_) => DEFAULT_DURATION,
    };
    if duration < MIN_DURATION {
        bail!(
            "{DURATION_ENV} must be at least {} s",
            MIN_DURATION.as_secs()
        );
    }
    Ok(duration)
}

/// A deterministic Ed25519 account of `seed`.
fn account(seed: u8) -> (AccountId, KeyPair) {
    let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
    (AccountId::new(key.public_key().clone()), key)
}

/// The account routed to the fixed lane.
fn fixed_lane_account() -> (AccountId, KeyPair) {
    account(0xF0)
}

/// An account whose default route is the elastic lane once it is open (shard 1 of 2).
fn elastic_lane_account() -> (AccountId, KeyPair) {
    (1u8..=u8::MAX)
        .map(account)
        .find(|(id, _)| iroha_core::sumeragi::lanes::routing::default_shard(id, 2) == 1)
        .expect("a seed whose account lies on the second shard")
}

/// Fixed lane 2 (the whole validator set, the fixed-lane account's transactions) and one
/// elastic lane (16) opened by default-route utilization.
fn lane_policy(topology: &[GenesisTopologyEntry]) -> SumeragiLanePolicy {
    let mut committee: Vec<SumeragiLaneMember> = topology
        .iter()
        .map(|entry| SumeragiLaneMember {
            peer: entry.peer.clone(),
            pop: entry
                .pop_bytes()
                .expect("a well-formed PoP")
                .expect("every validator provides a PoP"),
        })
        .collect();
    committee.sort_by(|left, right| left.peer.cmp(&right.peer));
    SumeragiLanePolicy {
        da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
        anchor_freshness: 64,
        max_merge_blocks: 16,
        stall_window: 10_000,
        lane_params: SumeragiParameters::default(),
        fixed: vec![SumeragiFixedLane {
            lane: FIXED_LANE,
            dataspace: DataSpaceId::new(0),
            committee,
        }],
        routes: vec![SumeragiLaneRoute {
            lane: FIXED_LANE,
            account: Some(
                fixed_lane_account()
                    .0
                    .canonical_i105()
                    .expect("fixed account"),
            ),
            instruction: None,
        }],
        autoscale: Some(SumeragiLaneAutoscale {
            min_lane: ELASTIC_LANE,
            max_lane_exclusive: LaneId::new(17),
            dataspace: DataSpaceId::new(0),
            committee_size: 4,
            per_lane_target_tps: 1,
            window: 3,
            scale_out_permille: 300,
            scale_in_permille: 150,
            cooldown: 3,
        }),
    }
}

fn builder() -> NetworkBuilder {
    super::zero_fee_lane_network_builder()
        .with_config_layer(|layer| {
            // Preserve the driver's audit lines for independent analysis.
            layer
                .write(["logger", "format"], "json")
                .write(["logger", "filter"], AUDIT_LOG_FILTER);
        })
        .with_genesis_post_topology_isi_from(|topology| {
            vec![
                SetParameter::new(Parameter::Custom(
                    lane_policy(topology).into_custom_parameter(),
                ))
                .into(),
            ]
        })
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64() * 1000.0)
}

/// Observe every configured validator. Checks only run outside scheduled downtime.
fn min_committed_height(network: &Network) -> Result<u64> {
    let mut lowest = u64::MAX;
    for peer in network.peers() {
        let status = peer.client().client().get_sumeragi_status()?;
        if let Some(halted) = status.halted {
            bail!("peer {} halted: {halted:?}", peer.id());
        }
        lowest = lowest.min(status.committed_height);
    }
    if lowest == u64::MAX {
        bail!("no peer is running");
    }
    Ok(lowest)
}

/// One running peer's lane records by lane.
fn lane_records(peer: &NetworkPeer) -> Result<BTreeMap<LaneId, SumeragiLaneRecord>> {
    let mut records = BTreeMap::new();
    for status in peer.client().client().get_sumeragi_lanes()? {
        ensure!(
            records.insert(status.record.lane, status.record).is_none(),
            "duplicate live lane ID on {}",
            peer.id()
        );
    }
    Ok(records)
}

/// Wait until `condition` holds, polling every 250 ms.
fn wait_until(
    limit: Duration,
    what: &str,
    mut condition: impl FnMut() -> Result<bool>,
) -> Result<()> {
    let deadline = Instant::now() + limit;
    loop {
        if condition().unwrap_or(false) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            bail!("{what} within {limit:?}");
        }
        thread::sleep(Duration::from_millis(250));
    }
}

/// A commit-latency sample of one `Applied`-finality submission.
#[derive(Clone, Copy)]
struct Probe {
    start_ms: f64,
    end_ms: f64,
    ok: bool,
}

/// Coordinate a planned stop with the choice of ingress. A running process
/// can otherwise exit after selection but before it has relayed an input.
/// Never hold the bookkeeping lock during a network call.
#[derive(Default)]
struct LoadIngress {
    draining: Option<usize>,
    active: [usize; 4],
}

impl LoadIngress {
    fn reserve(&mut self, sequence: u64, running: impl Fn(usize) -> bool) -> Option<usize> {
        let count = self.active.len();
        let index = (0..count)
            .cycle()
            .skip((sequence % count as u64) as usize)
            .take(count)
            .filter(|&index| self.draining != Some(index) && running(index))
            .min_by_key(|&index| self.active[index])?;
        self.active[index] += 1;
        Some(index)
    }

    fn finish(&mut self, index: usize) {
        self.active[index] = self.active[index].checked_sub(1).expect("reserved ingress");
    }

    fn drain(&mut self, index: usize) -> bool {
        self.draining = Some(index);
        self.active[index] == 0
    }

    fn resume(&mut self, index: usize, applied: u64, initial_tip: u64, live_min: u64) -> bool {
        if self.draining != Some(index)
            || self.active[index] != 0
            || initial_tip == 0
            || live_min == 0
            || applied < initial_tip.max(live_min)
        {
            return false;
        }
        self.draining = None;
        true
    }
}

#[test]
fn planned_restart_drains_original_calls_and_keeps_other_ingress_live() {
    let mut ingress = LoadIngress::default();
    // Submission 99 selects the third restart victim just before the stop.
    assert_eq!(ingress.reserve(99, |_| true), Some(3));
    assert_eq!(ingress.reserve(103, |i| i == 3), Some(3));
    assert!(!ingress.drain(3));
    assert_eq!(ingress.reserve(107, |i| i != 0), Some(1));
    ingress.finish(3);
    assert!(!ingress.drain(3));
    ingress.finish(3);
    assert!(ingress.drain(3));
    assert_eq!(ingress.reserve(111, |i| i == 3), None);
    assert!(!ingress.resume(1, 20, 20, 20));
    assert!(ingress.resume(3, 20, 20, 20));
    assert_eq!(ingress.reserve(111, |_| true), Some(3));
    ingress.finish(1);
    ingress.finish(3);
    assert_eq!(ingress.active, [0; 4]);
}

#[test]
fn replaying_ingress_stays_excluded_while_simultaneous_callers_spread() {
    let mut ingress = LoadIngress::default();
    assert!(ingress.drain(3));
    // All three submitters can have the same sequence. Keep their original
    // calls independent even when they would select the same first peer.
    for index in 0..3 {
        assert_eq!(ingress.reserve(3, |_| true), Some(index));
    }
    assert_eq!(ingress.active, [1, 1, 1, 0]);
    assert!(!ingress.resume(3, 206, 350, 349));
    assert!(!ingress.resume(3, 349, 350, 349));
    assert!(!ingress.resume(3, 350, 350, 353));
    assert_eq!(ingress.reserve(3, |i| i == 3), None);
    assert!(ingress.resume(3, 353, 350, 353));
    assert_eq!(ingress.reserve(3, |_| true), Some(3));
    for index in 0..4 {
        ingress.finish(index);
    }
    assert_eq!(ingress.active, [0; 4]);
}

/// The first restart needs at least one full progress window. Once startup
/// has been measured, reserve the longest stop-to-start time and both
/// post-restart windows before choosing another victim.
fn restart_fits(remaining: Duration, longest_restart: Option<Duration>) -> bool {
    let required = match longest_restart {
        None => DOWNTIME + CHECK_WINDOW,
        Some(elapsed) => elapsed.max(DOWNTIME).saturating_add(CHECK_WINDOW * 2),
    };
    remaining > required
}

#[test]
fn restart_schedule_accounts_for_measured_startup_and_ingress_drain() {
    assert!(restart_fits(
        MIN_DURATION.checked_sub(CHECK_WINDOW).unwrap(),
        None
    ));
    assert!(!restart_fits(DOWNTIME + CHECK_WINDOW, None));
    // The fifth stop and startup took 90.669 s. With only 98 s left,
    // the next restart would run past the workload before replay began.
    let previous = Some(Duration::from_millis(90_669));
    assert!(!restart_fits(Duration::from_secs(98), previous));
    let budget = Duration::from_millis(180_669);
    assert!(restart_fits(budget + Duration::from_millis(1), previous));
    assert!(!restart_fits(budget, previous));
    assert!(!restart_fits(Duration::MAX, Some(Duration::MAX)));
}

/// Load of one account: `Log` transactions submitted one at a time through a running peer.
struct Submitter {
    name: &'static str,
    account: AccountId,
    key: KeyPair,
    submitted: Arc<AtomicU64>,
    failed: Arc<AtomicU64>,
}

impl Submitter {
    fn new(name: &'static str, (account, key): (AccountId, KeyPair)) -> Self {
        Self {
            name,
            account,
            key,
            submitted: Arc::new(AtomicU64::new(0)),
            failed: Arc::new(AtomicU64::new(0)),
        }
    }

    fn spawn(
        &self,
        peers: Vec<NetworkPeer>,
        ingress: Arc<Mutex<LoadIngress>>,
        stop: Arc<AtomicBool>,
        probes: Arc<Mutex<Vec<Probe>>>,
    ) -> thread::JoinHandle<()> {
        let (name, account, key) = (self.name, self.account.clone(), self.key.clone());
        let (submitted, failed) = (Arc::clone(&self.submitted), Arc::clone(&self.failed));
        thread::spawn(move || {
            let mut sequence = 0u64;
            while !stop.load(Ordering::Relaxed) {
                sequence += 1;
                let selected = ingress
                    .lock()
                    .expect("ingress lock")
                    .reserve(sequence, |index| peers[index].is_running());
                let Some(index) = selected else {
                    thread::sleep(Duration::from_millis(200));
                    continue;
                };
                let start_ms = now_ms();
                let result = peers[index]
                    .client_for(&account, key.private_key().clone())
                    .submit(
                        Log::new(Level::INFO, format!("lane soak {name} {sequence}")),
                        FeePaymentIntent::authority(Vec::new(), None),
                    );
                let probe = Probe {
                    start_ms,
                    end_ms: now_ms(),
                    ok: result.is_ok(),
                };
                ingress.lock().expect("ingress lock").finish(index);
                probes.lock().expect("probe lock").push(probe);
                if result.is_ok() {
                    submitted.fetch_add(1, Ordering::Relaxed);
                } else {
                    failed.fetch_add(1, Ordering::Relaxed);
                    thread::sleep(Duration::from_millis(500));
                }
            }
        })
    }
}

/// Progress between check windows: the global chain, the fixed lane's merged frontier and its
/// merge height advance in every window; the elastic lane is tracked.
struct Progress {
    height: u64,
    fixed: (u64, u64),
    checked: u32,
    elastic_opened: bool,
    elastic_merged: u64,
}

impl Progress {
    fn new(height: u64) -> Self {
        Self {
            height,
            fixed: (0, 0),
            checked: 0,
            elastic_opened: false,
            elastic_merged: 0,
        }
    }

    /// Wait one [`CHECK_WINDOW`] and judge it; `false` when the soak ends first (an incomplete
    /// window is not judged).
    fn check_after(
        &mut self,
        network: &Network,
        deadline: Instant,
        start: Instant,
    ) -> Result<bool> {
        let end = start + CHECK_WINDOW;
        if end > deadline {
            thread::sleep(deadline.saturating_duration_since(Instant::now()));
            return Ok(false);
        }
        thread::sleep(end.saturating_duration_since(Instant::now()));
        let height = min_committed_height(network)?;
        if height <= self.height {
            bail!(
                "the global chain did not advance past {} in {CHECK_WINDOW:?}",
                self.height
            );
        }
        self.height = height;
        let peers = network.peers();
        let peer = peers.first().ok_or_else(|| eyre!("no peer is running"))?;
        let records = lane_records(peer)?;
        let fixed = records
            .get(&FIXED_LANE)
            .ok_or_else(|| eyre!("the fixed lane disappeared"))?;
        let frontier = (fixed.merged.height, fixed.merged_at);
        if frontier.0 <= self.fixed.0 || frontier.1 <= self.fixed.1 {
            bail!(
                "the fixed lane did not merge in {CHECK_WINDOW:?}: frontier {frontier:?}, before {:?}",
                self.fixed
            );
        }
        self.fixed = frontier;
        if let Some(elastic) = records.get(&ELASTIC_LANE) {
            self.elastic_opened = true;
            self.elastic_merged = self.elastic_merged.max(elastic.merged.height);
        }
        self.checked += 1;
        Ok(true)
    }

    /// The elastic lane opened under default-route load and had blocks merged.
    fn require_elastic_lane(&self) -> Result<()> {
        if self.checked < 2 {
            bail!(
                "the soak judged {} windows; it needs a longer duration",
                self.checked
            );
        }
        if !self.elastic_opened {
            bail!("the elastic lane never opened under default-route load");
        }
        if self.elastic_merged == 0 {
            bail!("the elastic lane opened but never had a block merged");
        }
        Ok(())
    }
}

/// One process lifetime of a peer, for the soak export.
struct BootRecord {
    peer: usize,
    index: u32,
    start_ms: f64,
    end_ms: Option<f64>,
    ended: &'static str,
    log: Option<PathBuf>,
}

/// A signed short closing interval for replay checks without a preceding timed load.
fn lifecycle_builder() -> NetworkBuilder {
    super::zero_fee_lane_network_builder().with_genesis_post_topology_isi_from(|topology| {
        let mut policy = lane_policy(topology);
        // Keep the signed closing interval short. A full window of fixed work
        // closes the lane even on hosts where a three-voter commit takes seconds.
        policy.anchor_freshness = 4;
        let scale = policy.autoscale.as_mut().expect("elastic policy");
        scale.scale_in_permille = 1;
        scale.scale_out_permille = 2;
        vec![SetParameter::new(Parameter::Custom(policy.into_custom_parameter())).into()]
    })
}

/// One bounded burst of distinct second-shard transactions. Waiting for a
/// status read between each admission can leave the measured rate below
/// the signed scale-out threshold after a long chain replay. Submit once,
/// then require local State to account for every original before continuing.
fn elastic_burst(
    client: &iroha::blocking::Client,
    round: u8,
    burst: u8,
) -> Result<(u64, HashOf<SignedTransaction>)> {
    let account = client.account_client();
    let mut hashes = Vec::with_capacity(4);
    for index in 0..4 {
        let mut payload =
            account.prepare_transaction(iroha::client::AccountTransactionDraft::new(
                [iroha_data_model::isi::InstructionBox::from(Log::new(
                    Level::INFO,
                    format!("elastic {round} {burst} {index}"),
                ))],
                FeePaymentIntent::authority(Vec::new(), None),
                Default::default(),
            ))?;
        let quote = client
            .quote_fees(iroha::client::FeeQuoteRequest::AccountSignature { payload: &payload })?;
        ensure!(
            payload
                .fee_payment
                .has_same_payer_and_gas_bound(&quote.intent),
            "elastic quote changed payer or gas bound"
        );
        payload.fee_payment = quote.intent;
        let tx = account.sign_transaction(payload)?;
        let hash = tx.hash();
        ensure!(!hashes.contains(&hash), "duplicate burst input");
        ensure!(
            client.submit_transaction(&tx)? == hash,
            "unexpected admission hash"
        );
        hashes.push(hash);
    }
    let mut last = None;
    for hash in hashes {
        let height = client
            .wait_for_transaction_applied_local(hash, Default::default())?
            .block_height
            .ok_or_else(|| eyre!("missing elastic height"))?;
        last = last.max(Some((height, hash)));
    }
    last.ok_or_else(|| eyre!("missing burst inputs"))
}

/// Establish an applied transaction carried by the current elastic incarnation.
fn open_elastic_lane(
    source: &NetworkPeer,
    round: u8,
) -> Result<(SumeragiLaneRecord, HashOf<SignedTransaction>)> {
    let (id, key) = elastic_lane_account();
    let elastic = source.client_for(&id, key.private_key().clone());
    let mut incarnation = None;
    let mut last_height = 0;
    for burst in 0..16 {
        let (height, hash) = elastic_burst(&elastic, round, burst)?;
        ensure!(height > last_height, "elastic input did not advance Global");
        last_height = height;
        let Some(record) = lane_records(source)?.remove(&ELASTIC_LANE) else {
            ensure!(
                incarnation.is_none(),
                "elastic lane disappeared during scale-out"
            );
            continue;
        };
        ensure!(
            record.incarnation == *incarnation.get_or_insert(record.incarnation)
                && record.active_from == record.created_at + 2,
            "elastic lane changed before its first witnessed merge"
        );
        if record.merged.height > 0
            && record.merged_at > record.active_from
            && record.merged_at == height
            && record.admits_anchor(height)
        {
            super::require_merged_input(source, &record, hash)?;
            return Ok((record, hash));
        }
        ensure!(
            record.closing.is_none(),
            "elastic lane closed without a witnessed merge at {height}, created at {}",
            record.created_at
        );
    }
    bail!(
        "no newly merged elastic work in round {round} through {last_height}, opened: {}",
        incarnation.is_some()
    )
}

/// Exercise all three restart boundaries even if an extended workload fails earlier.
#[test]
fn elastic_lane_restarts_during_closing_after_retirement_and_after_recreation() -> Result<()> {
    init_instruction_registry();
    let Some((network, rt)) = sandbox::start_network_blocking_or_skip(
        lifecycle_builder(),
        stringify!(elastic_lane_restarts_during_closing_after_retirement_and_after_recreation),
    )?
    else {
        return Ok(());
    };
    let result = (|| -> Result<()> {
        wait_until(network.sync_timeout(), "missing genesis", || {
            Ok(min_committed_height(&network)? == 1)
        })?;
        let source = &network.peers()[0];
        let (id, key) = elastic_lane_account();
        for account in [fixed_lane_account().0, id.clone()] {
            source.client().submit(
                Register::account(Account::new(account)),
                FeePaymentIntent::authority(Vec::new(), None),
            )?;
        }
        // Reproduce a timed stop just after scale-out, before the new
        // incarnation has merged any work. Only drive the default route
        // until creation so no elastic transaction is in flight.
        let elastic = source.client_for(&id, key.private_key().clone());
        for index in 0..8 {
            if lane_records(source)?.contains_key(&ELASTIC_LANE) {
                break;
            }
            elastic.submit(
                Log::new(Level::INFO, format!("before drain {index}")),
                FeePaymentIntent::authority(Vec::new(), None),
            )?;
        }
        ensure!(
            lane_records(source)?
                .get(&ELASTIC_LANE)
                .is_some_and(|record| record.merged.height == 0),
            "fixture needs an unmerged elastic incarnation"
        );
        agree(&network, 1)?;
        drain_and_recreate(&network, &rt)?;
        Ok(())
    })();
    rt.block_on(network.shutdown());
    result
}

/// A validator with no first QC for the retired incarnation must catch up while the
/// original committee is already running a different instance under the same lane ID.
#[test]
fn late_peer_replays_retired_elastic_lane_after_same_number_recreation() -> Result<()> {
    init_instruction_registry();
    let Some((network, rt)) = sandbox::start_network_blocking_or_skip(
        lifecycle_builder(),
        stringify!(late_peer_replays_retired_elastic_lane_after_same_number_recreation),
    )?
    else {
        return Ok(());
    };
    let result = (|| -> Result<()> {
        wait_until(network.sync_timeout(), "missing genesis", || {
            Ok(min_committed_height(&network)? == 1)
        })?;
        let peers = network.peers();
        let source = &peers[0];
        let returning = &peers[3];
        rt.block_on(super::stop_lane_peer(returning))?;
        let (fixed_id, fixed_key) = fixed_lane_account();
        let (elastic_id, elastic_key) = elastic_lane_account();
        for account in [&fixed_id, &elastic_id] {
            source.client().submit(
                Register::account(Account::new(account.clone())),
                FeePaymentIntent::authority(Vec::new(), None),
            )?;
        }
        let fixed = source.client_for(&fixed_id, fixed_key.private_key().clone());
        let (original, hash) = open_elastic_lane(source, 0)?;
        let mut retirement = None;
        for index in 0..16 {
            let fixed_hash = fixed.submit(
                Log::new(Level::INFO, format!("fixed {index}")),
                FeePaymentIntent::authority(Vec::new(), None),
            )?;
            let applied =
                fixed.wait_for_transaction_applied_local(fixed_hash, Default::default())?;
            let records = lane_records(source)?;
            let Some(record) = records.get(&ELASTIC_LANE) else {
                ensure!(retirement.is_some() && applied.block_height == retirement);
                break;
            };
            ensure!(record.incarnation == original.incarnation);
            retirement = record.retirement_height();
        }
        ensure!(!lane_records(source)?.contains_key(&ELASTIC_LANE));
        let (replacement, _) = open_elastic_lane(source, 1)?;
        ensure!(replacement.incarnation != original.incarnation);
        ensure!(replacement.created_at > retirement.ok_or_else(|| eyre!("no closing interval"))?);

        // The only activity from here on is catch-up and local observation.
        rt.block_on(super::restart_peer(&network, returning))?;
        agree(&network, replacement.merged_at)?;
        let reader = returning.client_for(&elastic_id, elastic_key.private_key().clone());
        let recovered = reader.wait_for_transaction_applied_local(hash, Default::default())?;
        ensure!(recovered.block_height == Some(original.merged_at));
        ensure!(min_committed_height(&network)? == replacement.merged_at);
        Ok(())
    })();
    rt.block_on(network.shutdown());
    result
}

#[test]
#[ignore = "long-running P2P lane soak; length from SUMERAGI_LANES_SOAK_SECS"]
fn lanes_progress_merge_and_agree_under_load_and_restarts() -> Result<()> {
    let duration = soak_duration()?;
    let out = std::env::var_os(OUT_ENV).map(PathBuf::from);
    if let Some(path) = &out {
        fs::create_dir_all(path)?;
        ensure!(
            path.read_dir()?.next().is_none(),
            "lane soak evidence directory is not empty"
        );
    }
    init_instruction_registry();
    let Some((network, rt)) = sandbox::start_network_blocking_or_skip(
        builder(),
        stringify!(lanes_progress_merge_and_agree_under_load_and_restarts),
    )?
    else {
        return Ok(());
    };
    let started_ms = now_ms();
    let result = soak(&network, &rt, duration, started_ms, out.as_deref())
        .and_then(|()| drain_and_recreate(&network, &rt));
    rt.block_on(async { network.shutdown().await });
    let lifecycle = result?;
    if let Some(path) = out {
        fs::write(
            path.join("lifecycle.json"),
            norito::json::to_json_pretty(&lifecycle)?,
        )?;
    }
    Ok(())
}

fn soak(
    network: &SerializedNetwork,
    rt: &Runtime,
    duration: Duration,
    started_ms: f64,
    out: Option<&Path>,
) -> Result<()> {
    let peers = network.peers().clone();
    let mut boots: Vec<BootRecord> = (0..peers.len())
        .map(|peer| BootRecord {
            peer,
            index: 0,
            start_ms: started_ms,
            end_ms: None,
            ended: "running",
            log: None,
        })
        .collect();
    let mut windows: Vec<(f64, f64, usize)> = Vec::new();
    wait_until(
        network.sync_timeout(),
        "the network did not commit height 1",
        || Ok(min_committed_height(network)? >= 1),
    )?;
    // Register the two load accounts (global-lane transactions); two commits also take the
    // global chain past the fixed lane's activation height.
    for (account, _) in [fixed_lane_account(), elastic_lane_account()] {
        peers[0].client().submit(
            Register::account(Account::new(account)),
            FeePaymentIntent::authority(Vec::new(), None),
        )?;
    }
    wait_until(
        Duration::from_secs(90),
        "not every peer runs the fixed lane",
        || {
            Ok(network.peers().iter().all(|peer| {
                peer.client()
                    .client()
                    .get_sumeragi_lanes()
                    .is_ok_and(|lanes| {
                        lanes.iter().any(|status| {
                            status.record.lane == FIXED_LANE
                                && status
                                    .instance
                                    .as_ref()
                                    .is_some_and(|instance| instance.halted.is_none())
                        })
                    })
            }))
        },
    )?;

    let stop = Arc::new(AtomicBool::new(false));
    let probes = Arc::new(Mutex::new(Vec::new()));
    let submitters = [
        Submitter::new("fixed", fixed_lane_account()),
        Submitter::new(
            "default",
            (
                iroha_test_samples::ALICE_ID.clone(),
                iroha_test_samples::ALICE_KEYPAIR.clone(),
            ),
        ),
        Submitter::new("elastic", elastic_lane_account()),
    ];
    let ingress = LoadIngress::default();
    ensure!(
        peers.len() == ingress.active.len(),
        "expected four soak peers"
    );
    let ingress = Arc::new(Mutex::new(ingress));
    let handles: Vec<_> = submitters
        .iter()
        .map(|submitter| {
            submitter.spawn(
                peers.clone(),
                Arc::clone(&ingress),
                Arc::clone(&stop),
                Arc::clone(&probes),
            )
        })
        .collect();

    let mut observed_tip = 0;
    let outcome = (|| -> Result<()> {
        let deadline = Instant::now() + duration;
        let mut progress = Progress::new(min_committed_height(network)?);
        // A fault-free window first, then cycles of one managed restart followed by two
        // windows that must each show progress.
        progress.check_after(network, deadline, Instant::now())?;
        let mut victim = 0usize;
        let mut longest_restart = None;
        'cycles: while restart_fits(
            deadline.saturating_duration_since(Instant::now()),
            longest_restart,
        ) {
            victim = (victim + 1) % peers.len();
            let peer = &peers[victim];
            let log = peer.latest_stdout_log_path();
            ensure!(
                peer.is_running(),
                "peer {} exited before its restart",
                peer.id()
            );
            // This wait remains part of the steady interval. Do not extend
            // the restart window to excuse slow or failed submissions.
            wait_until(CHECK_WINDOW, "original ingress calls did not drain", || {
                Ok(ingress.lock().expect("ingress lock").drain(victim))
            })?;
            let stop = Instant::now();
            if !restart_fits(deadline.saturating_duration_since(stop), longest_restart) {
                ingress.lock().expect("ingress lock").draining = None;
                break;
            }
            let stop_ms = now_ms();
            rt.block_on(super::stop_lane_peer(peer))?;
            if let Some(boot) = boots.iter_mut().rev().find(|boot| boot.peer == victim) {
                boot.end_ms = Some(stop_ms);
                boot.ended = "stopped";
                boot.log = log;
            }
            thread::sleep(DOWNTIME);
            let restart_begin_ms = now_ms();
            let started = rt.block_on(super::restart_peer(network, peer));
            let mut window_start = Instant::now();
            let elapsed = window_start.duration_since(stop);
            longest_restart = Some(longest_restart.unwrap_or_default().max(elapsed));
            let restart_ms = now_ms();
            windows.push((stop_ms, restart_ms, victim));
            let index = boots.iter().filter(|boot| boot.peer == victim).count();
            // A restart that fails is an exited lifetime of the peer (O-LIVE `unexpected-exit`
            // in the exported run), with the log that says why.
            let failed = started.is_err();
            boots.push(BootRecord {
                peer: victim,
                index: u32::try_from(index).unwrap_or(u32::MAX),
                start_ms: restart_begin_ms,
                end_ms: failed.then_some(restart_ms),
                ended: if failed { "exited:startup" } else { "running" },
                log: if failed {
                    peer.latest_stdout_log_path()
                } else {
                    None
                },
            });
            started?;
            // ServerStarted does not imply that replay has reached the live
            // chain. Catch-up is measured steady time. Keep the original
            // checks on all four validators and the three workers running.
            let mut initial_tip = None;
            let mut recovered = false;
            let mut remaining = 2_u8;
            loop {
                if !recovered {
                    let mut low = u64::MAX;
                    let mut high = 0;
                    for (index, other) in peers.iter().enumerate() {
                        if index == victim {
                            continue;
                        }
                        let status = other.client().client().get_sumeragi_status()?;
                        ensure!(status.halted.is_none(), "live peer {index} halted");
                        low = low.min(status.applied_height);
                        high = high.max(status.applied_height);
                    }
                    let status = peer.client().client().get_sumeragi_status()?;
                    ensure!(status.halted.is_none(), "returning peer {victim} halted");
                    observed_tip = observed_tip.max(high).max(status.applied_height);
                    recovered = ingress.lock().expect("ingress lock").resume(
                        victim,
                        status.applied_height,
                        *initial_tip.get_or_insert(high),
                        low,
                    );
                }
                if recovered && remaining == 0 {
                    break;
                }
                if !progress.check_after(network, deadline, window_start)? {
                    // An unfinished replay keeps this ingress closed. After the
                    // workers join, require agreement at or above the live tip
                    // without another submission or a second recovery timeout.
                    ensure!(
                        remaining < 2,
                        "no complete progress window after restarting peer {victim}"
                    );
                    break 'cycles;
                }
                remaining = remaining.saturating_sub(1);
                window_start = Instant::now();
            }
        }
        // Losing the time for another restart must not shorten the workload.
        // Judge any remaining full window and keep the submitters running
        // through the final partial window, which check_after does not judge.
        while progress.check_after(network, deadline, Instant::now())? {}
        observed_tip = observed_tip.max(progress.height);
        ensure!(!windows.is_empty(), "no validator was restarted under load");
        progress.require_elastic_lane()
    })();
    stop.store(true, Ordering::Relaxed);
    let mut workers_ok = true;
    for handle in handles {
        workers_ok &= handle.join().is_ok();
    }
    let result = outcome.and_then(|()| {
        ensure!(workers_ok, "a load worker panicked");
        for submitter in &submitters {
            ensure!(
                submitter.failed.load(Ordering::Relaxed) == 0,
                "the {} load had a failed submission",
                submitter.name
            );
            if submitter.submitted.load(Ordering::Relaxed) == 0 {
                bail!("the {} load never committed a transaction", submitter.name);
            }
        }
        agree(network, observed_tip)
    });

    // The run is exported whether it passed or not: the node logs and the timeline are what
    // `scripts/sumeragi_soak.py --analyze` judges a failure from.
    if let Some(out) = out {
        for (peer_index, peer) in peers.iter().enumerate() {
            if let Some(boot) = boots
                .iter_mut()
                .rev()
                .find(|boot| boot.peer == peer_index && boot.end_ms.is_none())
            {
                boot.end_ms = Some(now_ms());
                boot.ended = if peer.is_running() {
                    "running"
                } else {
                    "exited:unexpected"
                };
                boot.log = peer.latest_stdout_log_path();
            }
        }
        let load = submitters
            .iter()
            .map(|submitter| submitter.submitted.load(Ordering::Relaxed))
            .sum::<u64>();
        let attempted = load
            + submitters
                .iter()
                .map(|submitter| submitter.failed.load(Ordering::Relaxed))
                .sum::<u64>();
        let probes = probes.lock().expect("probe lock").clone();
        let exported = export(out, started_ms, &boots, &windows, &probes, load, attempted);
        // The soak's own failure is the one to report when both fail.
        if let Err(error) = exported {
            return result.and(Err(error));
        }
    }
    result
}

/// Exercise committed autoscale decisions with real work after the timed load. No worker is
/// submitting concurrently, so each new carrier can be checked at its exact applied height.
fn drain_and_recreate(network: &Network, rt: &Runtime) -> Result<Value> {
    let peers = network.peers();
    let source = &peers[0];
    let (account, key) = fixed_lane_account();
    let fixed = source.client_for(&account, key.private_key().clone());
    let (account, key) = elastic_lane_account();
    let submit_fixed = |sequence: u64| -> Result<u64> {
        let hash = fixed.submit(
            Log::new(Level::INFO, format!("lane lifecycle fixed {sequence}")),
            FeePaymentIntent::authority(Vec::new(), None),
        )?;
        let height = fixed
            .wait_for_transaction_applied_local(hash, Default::default())?
            .block_height
            .ok_or_else(|| eyre!("missing applied height for {hash}"))?;
        Ok(height)
    };
    let restart = |peer: &NetworkPeer| -> Result<()> {
        let records = lane_records(peer)?;
        let height = min_committed_height(network)?;
        rt.block_on(super::stop_lane_peer(peer))?;
        rt.block_on(super::restart_peer(network, peer))?;
        // No successor traffic may help this peer replay its original certified history.
        agree(network, height)?;
        ensure!(
            min_committed_height(network)? == height && lane_records(peer)? == records,
            "restart changed the applied tip or the original lane records"
        );
        Ok(())
    };
    let finish_closing = |closing: &SumeragiLaneRecord, mut height: u64| -> Result<u64> {
        let retirement = closing
            .retirement_height()
            .ok_or_else(|| eyre!("missing closing interval"))?;
        ensure!(height < retirement, "missed the closing interval");
        while height < retirement {
            let applied = submit_fixed(height)?;
            ensure!(applied == height + 1, "skipped a height during retirement");
            height = applied;
            let current = lane_records(source)?;
            if height < retirement {
                ensure!(
                    current
                        .get(&ELASTIC_LANE)
                        .is_some_and(|record| record.incarnation == closing.incarnation
                            && record.closing == closing.closing
                            && record.anchor_freshness == closing.anchor_freshness
                            && record.merged.height >= closing.merged.height),
                    "lost or rebound closing lane at {height}"
                );
            } else {
                ensure!(
                    !current.contains_key(&ELASTIC_LANE),
                    "lane still present at {retirement}"
                );
            }
        }
        Ok(height)
    };

    // The timed load can end between incarnations, during closing or
    // before a newly created lane has merged anything. Finish an existing
    // close at its exact boundary. Pin a fresh, proven dependency for the
    // three restarts instead of borrowing an earlier incarnation's progress.
    if let Some(closing) = lane_records(source)?.get(&ELASTIC_LANE)
        && closing.closing.is_some()
    {
        let retired_at = finish_closing(closing, min_committed_height(network)?)?;
        agree(network, retired_at)?;
    }
    let (original, original_hash) = open_elastic_lane(source, 0)?;
    agree(network, original.merged_at)?;
    let mut records = lane_records(source)?;
    ensure!(
        records.get(&ELASTIC_LANE) == Some(&original) && original.merged.height > 0,
        "drain must include the original globally merged lane dependency"
    );
    let incarnation = original.incarnation;
    let fixed_before = records[&FIXED_LANE].merged.height;
    let mut height = min_committed_height(network)?;
    // Fixed-lane inputs advance G but do not contribute to default-route utilization.
    // More than one full sample window and cooldown are available for a close decision.
    for _ in 0..8 {
        if records[&ELASTIC_LANE].closing.is_some() {
            break;
        }
        height = submit_fixed(height)?;
        records = lane_records(source)?;
        ensure!(
            records
                .get(&ELASTIC_LANE)
                .is_some_and(|record| record.incarnation == incarnation),
            "elastic lane replaced before close"
        );
    }
    let closing = &records[&ELASTIC_LANE];
    let retirement = closing
        .retirement_height()
        .ok_or_else(|| eyre!("idle elastic lane did not close"))?;
    ensure!(height < retirement, "missed the closing interval");
    agree(network, height)?;
    restart(&peers[1]).wrap_err("restart while the original elastic lane is closing")?;
    finish_closing(closing, height)?;
    ensure!(
        lane_records(source)?[&FIXED_LANE].merged.height > fixed_before,
        "independent fixed lane stopped merging while draining"
    );
    agree(network, retirement)?;
    restart(&peers[2]).wrap_err("restart after original elastic lane retirement")?;
    // Load returns on the second shard. The original ID must acquire a new genesis,
    // become active and actually merge a certified block on all four validators.
    let (record, _) = open_elastic_lane(source, 1)?;
    ensure!(
        record.incarnation != incarnation
            && record.created_at > retirement
            && record.closing.is_none(),
        "invalid recreated lane"
    );
    agree(network, record.merged_at)?;
    restart(&peers[3]).wrap_err("restart after the replacement elastic lane merged")?;
    // No further submission may help any peer recover the original.
    for peer in peers {
        let reader = peer.client_for(&account, key.private_key().clone());
        let recovered =
            reader.wait_for_transaction_applied_local(original_hash, Default::default())?;
        ensure!(recovered.block_height == Some(original.merged_at));
        ensure!(
            lane_records(peer)?.get(&ELASTIC_LANE) == Some(&record),
            "replacement changed after replay"
        );
    }
    Ok(object(vec![
        (
            "closing",
            Value::from(
                closing
                    .closing
                    .ok_or_else(|| eyre!("missing closing height"))?,
            ),
        ),
        ("anchor_freshness", Value::from(closing.anchor_freshness)),
        ("retired_at", Value::from(retirement)),
        ("created_at", Value::from(record.created_at)),
        ("active_from", Value::from(record.active_from)),
        ("merged_at", Value::from(record.merged_at)),
        ("original", Value::from(hex::encode(incarnation))),
        ("replacement", Value::from(hex::encode(record.incarnation))),
    ]))
}

/// A later poll cannot lower the tip already witnessed during load or drain.
fn converged(heights: &[(u64, u64)], target: &mut u64) -> bool {
    for &(applied, committed) in heights {
        *target = (*target).max(applied).max(committed);
    }
    *target > 0 && heights == [(*target, *target); 4]
}

#[test]
fn drain_requires_all_four_applied_at_the_highest_observed_commit() {
    let mut target = 692;
    assert!(!converged(&[(651, 692); 4], &mut target));
    let mut heights = [(716, 716); 4];
    heights[1] = (714, 716);
    assert!(!converged(&heights, &mut target));
    assert_eq!(target, 716);
    assert!(!converged(&[(714, 714); 4], &mut target));
    assert!(!converged(&[(716, 716); 3], &mut target));
    assert!(converged(&[(716, 716); 4], &mut target));
    assert!(!converged(&[(0, 0); 4], &mut 0));
}

/// Agreement after stopping submissions includes every configured peer and its applied tip.
fn agree(network: &Network, mut target: u64) -> Result<()> {
    /// One peer's committed header chain and its lane records.
    type PeerView = (
        Vec<HashOf<BlockHeader>>,
        BTreeMap<LaneId, SumeragiLaneRecord>,
    );
    wait_until(
        Duration::from_secs(120),
        "the peers did not converge on one height",
        || {
            let heights = network
                .peers()
                .iter()
                .map(|peer| {
                    let status = peer.client().client().get_sumeragi_status()?;
                    ensure!(status.halted.is_none());
                    Ok((status.applied_height, status.committed_height))
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(converged(&heights, &mut target))
        },
    )?;
    let genesis = network.network_id().into_genesis_hash();
    let mut reference: Option<PeerView> = None;
    for peer in network.peers() {
        // Torii rechecks the genesis reader's ledger permission on every block.
        // Bound the entire replay by one deadline and the observed applied tip.
        let reader =
            iroha::blocking::AccountClient::from_client(peer.client().account_client().clone())?;
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut stream = reader.blocks().subscribe(NonZeroU64::MIN)?;
        let mut headers = Vec::new();
        for height in 1..=target {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| eyre!("peer {} replay expired at {height}", peer.id()))?;
            let block = stream
                .recv(Some(remaining))?
                .ok_or_else(|| eyre!("peer {} replay ended before {height}", peer.id()))?;
            let header = block.header();
            let hash = header.hash();
            ensure!(
                header.height().get() == height
                    && header.prev_block_hash() == headers.last().copied()
                    && (height != 1 || hash == genesis),
                "peer {} returned a broken global chain at {height}",
                peer.id()
            );
            headers.push(hash);
        }
        stream.close()?;
        let lanes = lane_records(peer)?;
        let status = peer.client().client().get_sumeragi_status()?;
        ensure!(
            status.halted.is_none()
                && status.applied_height == target
                && status.committed_height == target,
            "peer {} did not remain at the agreed tip {target}",
            peer.id()
        );
        match &reference {
            None => reference = Some((headers, lanes)),
            Some((expected_headers, expected_lanes)) => {
                if &headers != expected_headers {
                    bail!("peer {} disagrees on the global chain", peer.id());
                }
                if &lanes != expected_lanes {
                    bail!("peer {} disagrees on the lane records", peer.id());
                }
            }
        }
    }
    Ok(())
}

/// A JSON object of `entries`.
fn object(entries: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in entries {
        map.insert(key.to_owned(), value);
    }
    Value::from(map)
}

/// Write the run in the layout of `scripts/sumeragi_soak.py` for `--analyze`.
fn export(
    out: &Path,
    started_ms: f64,
    boots: &[BootRecord],
    windows: &[(f64, f64, usize)],
    probes: &[Probe],
    submitted: u64,
    attempted: u64,
) -> Result<()> {
    let end_ms = now_ms();
    for boot in boots {
        let target = out.join("logs").join(format!("peer{}", boot.peer));
        fs::create_dir_all(&target)?;
        if let Some(log) = &boot.log {
            fs::copy(log, target.join(format!("boot{}.log", boot.index)))
                .wrap_err_with(|| format!("copy {}", log.display()))?;
        }
    }
    let peer_names = |peers: &mut dyn Iterator<Item = usize>| {
        Value::from(
            peers
                .map(|peer| Value::from(format!("peer{peer}")))
                .collect::<Vec<_>>(),
        )
    };
    let timeline = object(vec![
        ("start_ms", Value::from(started_ms)),
        ("end_ms", Value::from(end_ms)),
        ("nodes", peer_names(&mut (0..4))),
        (
            "windows",
            Value::from(
                windows
                    .iter()
                    .map(|(start, end, peer)| {
                        object(vec![
                            ("start_ms", Value::from(*start)),
                            ("end_ms", Value::from(*end)),
                            ("kind", Value::from("restart")),
                            ("nodes", peer_names(&mut std::iter::once(*peer))),
                        ])
                    })
                    .collect::<Vec<_>>(),
            ),
        ),
        (
            "boots",
            Value::from(
                boots
                    .iter()
                    .map(|boot| {
                        object(vec![
                            ("node", Value::from(format!("peer{}", boot.peer))),
                            ("index", Value::from(boot.index)),
                            ("start_ms", Value::from(boot.start_ms)),
                            ("end_ms", boot.end_ms.map_or(Value::Null, Value::from)),
                            ("ended", Value::from(boot.ended)),
                        ])
                    })
                    .collect::<Vec<_>>(),
            ),
        ),
        (
            "tolerated_exit_kinds",
            Value::from(vec![Value::from("disk")]),
        ),
    ]);
    let run = object(vec![
        (
            "source",
            Value::from("integration_tests/tests/sumeragi_lanes_soak.rs"),
        ),
        ("validators", Value::from(4u32)),
        ("faults", Value::from(vec![Value::from("restart")])),
        ("net_mode", Value::from("off")),
        ("platform", Value::from(std::env::consts::OS)),
        ("duration_s", Value::from((end_ms - started_ms) / 1000.0)),
        (
            "thresholds",
            object(vec![
                // The soak's own bound: every running peer advances in every check window. It
                // is shorter than the fault-free intervals (two windows between restarts), so
                // O-LIVE can judge them.
                (
                    "live_bound_ms",
                    Value::from(u64::try_from(CHECK_WINDOW.as_millis()).unwrap_or(u64::MAX)),
                ),
                ("max_gap_p99_ms", Value::from(15_000.0)),
                ("max_gap_ms", Value::from(60_000.0)),
                ("max_latency_p99_ms", Value::from(60_000.0)),
                ("min_tps", Value::from(0.0)),
                ("warmup_heights", Value::from(5u32)),
            ]),
        ),
    ]);
    let load = object(vec![
        ("submitted", Value::from(submitted)),
        ("attempted", Value::from(attempted)),
        ("samples", Value::from(Vec::<Value>::new())),
        (
            "probes",
            Value::from(
                probes
                    .iter()
                    .map(|probe| {
                        object(vec![
                            ("start_ms", Value::from(probe.start_ms)),
                            ("end_ms", Value::from(probe.end_ms)),
                            ("ok", Value::from(probe.ok)),
                        ])
                    })
                    .collect::<Vec<_>>(),
            ),
        ),
    ]);
    fs::create_dir_all(out)?;
    fs::write(
        out.join("timeline.json"),
        norito::json::to_json_pretty(&timeline)?,
    )?;
    fs::write(out.join("run.json"), norito::json::to_json_pretty(&run)?)?;
    fs::write(out.join("load.json"), norito::json::to_json_pretty(&load)?)?;
    Ok(())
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
