//! In-node SCCP keeper (`specs/sccp.md` §4.13.4).
//!
//! The keeper is a supervised task of its own. It signs with a node-local Ed25519 keeper key
//! that it generates on first start into the owner-only key directory ([`key_store`]). The key
//! is neither registered nor funded: every transaction the keeper submits is fee-exempt on
//! success, and an exempt keeper advance is admitted from any authority (§4.19). An unusable
//! key directory leaves the keeper inert (`sccp_keeper_unconfigured`); the node never aborts
//! because of SCCP.
//!
//! # Duties
//!
//! **Light-client advances** (`[sccp.light_client_keeper]`). The keeper keeps Taira's inbound
//! light clients fresh: when a light client's head is older than `advance_after` (default
//! `ws_bound_ms / 4`, on BSC one hour), it builds an advance from the configured (or compiled
//! public) endpoints
//! and submits it fee-exempt from the keeper key's account. Each advance is stepped to the
//! light client's `max_updates_per_advance` and the keeper's `max_advance_bytes` (the builders
//! keep the longest prefix of updates that fits), so a light client far behind catches up over
//! several polls instead of being dropped; an advance that still does not fit is dropped with
//! a warning instead of being submitted. Several keepers are harmless: the advance carries the
//! expected state hash, so only the first one moves the head and the rest fail admission
//! instead of paying. Ethereum and BSC advances use HTTP endpoints, TON advances ADNL
//! liteservers, and Solana advances HTTP endpoints and the repair ports of the validators that
//! these name. A Solana light client must learn the validators of each epoch during the epoch
//! before; the keeper warns when most of an epoch has passed without that.
//!
//! **Progress keepalives** (`[sccp.keeper].keepalive`, §4.7.4) run independently of
//! remote light clients for heartbeats, reconciliation and committed scheduled Time outputs.
//! Each current validator waits its canonical committee stagger (one second per rank for
//! reconciliation and scheduled Time work), retires
//! its stale pending carrier, and signs fresh due work with the keeper key.
//! Parliament item scheduling awaits the authoritative due-work iterator.
//!
//! The L5 feed advances a light client whose finalized source time has not passed the
//! deadline of a retained ended generation, once the source chain can have finalized a block
//! after it. Bounded cursors visit pending generations and
//! route revisions fairly, without cloning their histories.
//!
//! **Destination watch** (`[sccp.keeper].watch`) reads bounded EVM log ranges and TON
//! transaction pages, including older-history backfill. Dense EVM pages shrink toward
//! the edge being scanned. A generation ahead of local State schedules a bounded rescan
//! once the local committee catches up, so it cannot hide the original rotation.
//! Before submission the keeper checks certificates against original State and the
//! retained anchor roots. It retires duplicates under §4.9 step 7. Queue admission
//! skips the node-wide pairing bucket shared by remote submissions and still verifies
//! the pairing. Cursor storage has a finite allocation pool. Local refusal retains
//! the discovery position.
//!
//! # Task structure of the light-client duty
//!
//! Each network is a [`Lane`] with its own schedule, so a slow, firewalled or hostile endpoint
//! of one chain delays neither block production nor the other chains. The lanes run
//! concurrently and a poll of one lane is:
//!
//! 1. **Read** ([`KeeperHost::local`], on a blocking worker): take one committed state view,
//!    copy out the light client and whether it aged out of its weak-subjectivity window at the
//!    latest committed block time, and drop the view.
//! 2. **Decide** ([`decide`]): idle (SCCP absent or no light client), needs Parliament
//!    recovery (frozen or aged: no RPC is spent on it until it is re-initialized), fresh, or
//!    stale.
//! 3. **Build** (stale only, on a blocking worker that holds no state view): build the advance
//!    under the lane's [`PollBudget`] of `poll_budget`. A build still running after 5/4 ×
//!    `poll_budget` counts as a failed poll; the lane starts no other poll until it returns. An
//!    endpoint that fails midway yields the finished part of the advance. After any build that
//!    did not succeed in time the next one starts from another source selection, whether the
//!    endpoints served bad data, lagged or were too slow.
//! 4. **Submit** ([`KeeperHost::submit`]): recheck the original state/profile, verify the
//!    exact advance with Core admission using the original finite execution pool, then quote,
//!    sign and enqueue it. A completed invalid proof moves on to the next source selection;
//!    state/profile races and local resource refusal do not. A later enqueue/commit race is not evidence
//!    against the endpoint. Advances are fee-exempt on success (§4.19).
//!
//! A lane polls again `poll_interval` later plus up to a quarter of jitter; each consecutive
//! failed poll doubles that wait, up to 64 × `poll_interval` ([`Cadence`]). TON advances only
//! with a key block, one or two per validator round. A poll that finds no newer one waits up to
//! 8 × `poll_interval` and is healthy until the newest key block is a round old
//! ([`Poll::Waiting`]).
//!
//! `sccp_keeper_unconfigured` reports local key failure; `sccp_keeper_needs_recovery`
//! reports each network's frozen or aged light client. `sccp_keeper_poll_success` records
//! the latest advance and watch poll separately. These observations are not consensus inputs.

#[path = "sccp_keeper/health.rs"]
mod health;

#[path = "sccp_keeper/keepalive.rs"]
mod keepalive;
#[path = "sccp_keeper/key_store.rs"]
mod key_store;
#[path = "sccp_keeper/l5.rs"]
mod l5;
#[path = "sccp_keeper/watch.rs"]
mod watch;

use std::{
    sync::Arc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use eyre::WrapErr as _;
use iroha_config::parameters::actual::{SccpKeeper, SccpLightClientKeeper};
use iroha_core::{
    executor::quote_nexus_fee_admission_draft,
    queue::Queue,
    smartcontracts::isi::sccp::{
        admission,
        light_clients::{WorldLightClientView, admission_profiles, preverify_keeper_advance},
        store,
    },
    state::{State, StateReadOnly},
};
use iroha_crypto::KeyPair;
use iroha_data_model::{
    account::AccountId,
    bridge::SccpNetworkV1,
    isi::{InstructionBox, sccp::AdvanceSccpLightClientV1},
    sccp::{
        light_client::{
            SccpLcAdvanceBytesV1, SccpLcCheckpointV1, SccpLcConsensusSetV1, SccpLightClientV1,
        },
        registry::{SCCP_ROUTE_NETWORKS_V1 as ROUTES, SCCP_SOURCE_CHAINS_V1 as CHAINS},
    },
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use iroha_futures::supervisor::{Child, OnShutdown, ShutdownSignal};
use iroha_model_base::peer::PeerId;
use iroha_sccp::light_client::profile::{SccpChainProfilesV1, SolanaChainProfileV1};
use iroha_sccp_rpc::{
    BeaconClient, EvmClient, HttpEndpointKind, HttpTransport, PollBudget,
    builders::{
        AdvanceBudgetV1, BuildError, SourceChainBuilder, TairaLightClientView, bsc::BscBuilder,
        ethereum::EthereumBuilder, solana::SolanaBuilder, ton::TonBuilder,
    },
    endpoints::endpoint_seed,
    solana::SolanaClient,
    ton::LiteClient,
};
use tokio::task::{JoinHandle, JoinSet};

use self::key_store::KeyStore;
use crate::panic_recovery::{join_recoverable, recover_joined, spawn_blocking_recoverable};

/// How often the keeper looks for a new TON key block: TON light clients have no
/// `ws_bound_ms` (their freshness comes from the epoch's own validity).
const TON_ADVANCE_AFTER_MS: u64 = 3_600_000;
/// Longest a TON validator round lasts (mainnet configuration parameter 15; testnet rounds are
/// shorter). Every round starts with a key block, so an older newest one means that the
/// endpoints lag or the chain stands still.
const TON_ROUND_MS: u64 = 65_536_000;
/// How often the keeper advances BSC unless configured. BSC draws a new validator set in almost
/// every epoch (1,000 blocks, 450 s) and Taira has to learn each of them, so waiting longer saves
/// nothing. It would only leave recipients more to catch up than their self-claim carries. An
/// hour is eight sets, half of what one advance holds, so a missed poll costs no second one.
const BSC_ADVANCE_AFTER_MS: u64 = 3_600_000;
/// How often the keeper advances Solana unless configured. The validators of the next epoch can
/// be learned only within the current one, which lasts about two days.
const SOLANA_ADVANCE_AFTER_MS: u64 = 3 * 3_600_000;
/// Consecutive failed polls after which a lane's wait stops doubling: at most
/// `2^6 = 64 × poll_interval`.
const MAX_BACKOFF_DOUBLINGS: u32 = 6;
/// Consecutive waiting polls after which a lane's wait stops doubling: at most
/// `2^3 = 8 × poll_interval`. The TON epoch that signs the next key block ends hours after it.
const MAX_WAITING_DOUBLINGS: u32 = 3;
/// Shutdown wait of the keeper task: it holds no work that must finish.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(1);

/// Start the keeper of the node `peer` as its own supervised task.
///
/// The keeper key is loaded from `config`'s key directory, or generated into it on first
/// start, before the task is spawned. Returns no task when the keeper is disabled, when its
/// key directory is unusable, or when no duty is enabled.
pub fn start(
    state: Arc<State>,
    queue: Arc<Queue>,
    peer: &PeerId,
    config: &SccpKeeper,
    light_client_config: SccpLightClientKeeper,
    shutdown_signal: ShutdownSignal,
) -> Option<Child> {
    health::Health::Unconfigured(false).report();
    for network in CHAINS {
        health::Health::Recovery(network, false).report();
    }
    if !config.enabled {
        iroha_logger::info!("SCCP keeper disabled by configuration");
        return None;
    }
    let dir = config.key_dir_path();
    let key = match KeyStore::open(&dir).and_then(|store| store.load_or_generate()) {
        Ok(key) => key,
        Err(error) => {
            health::Health::Unconfigured(true).report();
            iroha_logger::error!(
                %error,
                health = "sccp_keeper_unconfigured",
                "SCCP keeper is inert: the keeper-key directory is unusable"
            );
            return None;
        }
    };
    iroha_logger::info!(
        keeper = %key.public_key(),
        key_dir = %dir.display(),
        "SCCP keeper key loaded"
    );
    // Seeds the starting endpoints and jitter per node, so validators sharing the compiled
    // endpoint lists spread over them.
    let seed = endpoint_seed(peer.to_string().as_bytes());
    let host = Arc::new(NodeHost {
        state,
        queue,
        key,
        l5_cursors: parking_lot::Mutex::default(),
    });
    if !config.keepalive && !config.watch {
        return start_advances(host, light_client_config, seed, shutdown_signal);
    }
    let keepalive_host = keepalive::NodeKeeper {
        host: Arc::clone(&host),
        peer: peer.clone(),
        stagger: config.keepalive_stagger,
    };
    let keepalive_enabled = config.keepalive;
    let watch_enabled = config.watch;
    let watch_config = light_client_config.clone();
    let watch_host = Arc::clone(&host);
    let task = tokio::task::spawn(async move {
        let advance_shutdown = shutdown_signal.clone();
        let advances = async move {
            if light_client_config.enabled {
                let config = Arc::new(light_client_config);
                let lanes = build(Arc::clone(&config), seed).await;
                run(lanes, host, config, advance_shutdown).await;
            } else {
                advance_shutdown.receive().await;
            }
        };
        let keepalives = async {
            if keepalive_enabled {
                keepalive::run(Arc::new(keepalive_host), shutdown_signal.clone()).await;
            } else {
                shutdown_signal.receive().await;
            }
        };
        let watching = async {
            if watch_enabled {
                watch::run(watch_host, watch_config, seed, shutdown_signal.clone()).await;
            } else {
                shutdown_signal.receive().await;
            }
        };
        tokio::join!(advances, keepalives, watching);
    });
    Some(Child::new(task, OnShutdown::Wait(SHUTDOWN_WAIT)))
}

/// Start the light-client advance duty as a supervised task, or return `None` when it is
/// disabled.
///
/// The task never exits before shutdown, also when no network has usable endpoints, because
/// the supervisor stops the node when a child exits early and the node never stops over SCCP.
fn start_advances<H: KeeperHost>(
    host: Arc<H>,
    config: SccpLightClientKeeper,
    seed: u64,
    shutdown_signal: ShutdownSignal,
) -> Option<Child> {
    if !config.enabled {
        iroha_logger::info!("SCCP light-client keeper disabled by configuration");
        return None;
    }
    let config = Arc::new(config);
    let task = tokio::task::spawn(async move {
        let lanes = build(Arc::clone(&config), seed).await;
        run(lanes, host, config, shutdown_signal).await;
    });
    Some(Child::new(task, OnShutdown::Wait(SHUTDOWN_WAIT)))
}

fn wall_clock_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Run `lanes` concurrently until `shutdown`, then stop them.
///
/// Returns only on shutdown. A lane that stops early (a bug) is logged and the other lanes go
/// on.
async fn run<H: KeeperHost>(
    lanes: Vec<Lane>,
    host: Arc<H>,
    config: Arc<SccpLightClientKeeper>,
    shutdown: ShutdownSignal,
) {
    let mut running = JoinSet::new();
    for lane in lanes {
        running.spawn(run_lane(
            lane,
            Arc::clone(&host),
            Arc::clone(&config),
            shutdown.clone(),
        ));
    }
    loop {
        tokio::select! {
            () = shutdown.receive() => break,
            Some(joined) = running.join_next() => {
                if joined.is_err() {
                    iroha_logger::error!("SCCP keeper: a network lane stopped unexpectedly");
                }
            }
        }
    }
    running.shutdown().await;
}

/// Poll one lane on its own schedule until `shutdown`.
async fn run_lane<H: KeeperHost>(
    mut lane: Lane,
    host: Arc<H>,
    config: Arc<SccpLightClientKeeper>,
    shutdown: ShutdownSignal,
) {
    let mut wait = lane.cadence.first();
    loop {
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = shutdown.receive() => return,
        }
        let poll = tokio::select! {
            poll = lane.poll(&host, &config) => poll,
            () = shutdown.receive() => return,
        };
        let healthy = poll != Poll::Failed;
        health::Health::Poll(lane.network, health::Duty::Advance, healthy).report();
        wait = match poll {
            Poll::Done => lane.cadence.after_success(),
            Poll::Waiting => lane.cadence.after_waiting(),
            Poll::Failed => lane.cadence.after_failure(),
        };
    }
}

/// One network's advance builder: an `iroha_sccp_rpc` builder in the node, a fake in tests.
///
/// Builds block on network I/O, so the keeper calls them only on blocking workers and never
/// while it holds a state view.
trait AdvanceSource: Send + Sync + 'static {
    /// Build an advance of `light_client`, stepped to `budget` (the longest prefix of at most
    /// `budget.max_items` items whose frame fits `budget.max_bytes`).
    ///
    /// # Errors
    ///
    /// Any endpoint failure, an inconsistent answer, or nothing beyond its head yet.
    fn advance(
        &self,
        profiles: &SccpChainProfilesV1,
        light_client: &StoredLightClient,
        budget: AdvanceBudgetV1,
    ) -> Result<SccpLcAdvanceBytesV1, BuildError>;

    /// The source selection the next build starts from. Does no I/O.
    fn selection(&self) -> usize;

    /// Start the next build from source selection `index`, modulo their number. Does no I/O.
    fn select(&self, index: usize);
}

/// A builder whose verifier profile follows the committed state.
trait ProfiledBuilder: SourceChainBuilder + Send + 'static {
    /// Build under the profile of this builder's network in `profiles`.
    ///
    /// # Errors
    ///
    /// `profiles` has none for it.
    fn adopt(&mut self, profiles: &SccpChainProfilesV1) -> Result<(), BuildError>;
}

impl ProfiledBuilder for EthereumBuilder {
    fn adopt(&mut self, profiles: &SccpChainProfilesV1) -> Result<(), BuildError> {
        let profile = profiles
            .ethereum_for(self.network())
            .ok_or_else(|| BuildError::Unavailable("missing Ethereum profile".into()))?;
        self.set_profile(*profile);
        Ok(())
    }
}

impl ProfiledBuilder for BscBuilder {
    fn adopt(&mut self, profiles: &SccpChainProfilesV1) -> Result<(), BuildError> {
        self.set_profile(profiles.bsc);
        Ok(())
    }
}

impl ProfiledBuilder for TonBuilder {
    fn adopt(&mut self, profiles: &SccpChainProfilesV1) -> Result<(), BuildError> {
        let profile = profiles
            .ton_for(self.network())
            .ok_or_else(|| BuildError::Unavailable("missing TON profile".into()))?;
        self.set_profile(*profile);
        Ok(())
    }
}

impl ProfiledBuilder for SolanaBuilder {
    fn adopt(&mut self, profiles: &SccpChainProfilesV1) -> Result<(), BuildError> {
        self.set_profile(profiles.solana_testnet);
        Ok(())
    }
}

impl<B: ProfiledBuilder> AdvanceSource for parking_lot::Mutex<B> {
    fn advance(
        &self,
        profiles: &SccpChainProfilesV1,
        light_client: &StoredLightClient,
        budget: AdvanceBudgetV1,
    ) -> Result<SccpLcAdvanceBytesV1, BuildError> {
        let mut source = self.lock();
        source.adopt(profiles)?;
        source.advance(light_client, budget)
    }

    fn selection(&self) -> usize {
        self.lock().selection()
    }

    fn select(&self, index: usize) {
        self.lock().select(index);
    }
}

/// A light client as one poll copied it out of local state, for the builder of its advance.
struct StoredLightClient {
    light_client: SccpLightClientV1,
    /// The signing sets that the builder of this network reads.
    sets: Vec<SccpLcConsensusSetV1>,
}

impl TairaLightClientView for StoredLightClient {
    fn light_client(&self) -> Result<SccpLightClientV1, BuildError> {
        Ok(self.light_client)
    }

    fn sets(&self) -> Result<Vec<SccpLcConsensusSetV1>, BuildError> {
        Ok(self.sets.clone())
    }

    fn checkpoint_covering(
        &self,
        _source_height: u64,
    ) -> Result<Option<SccpLcCheckpointV1>, BuildError> {
        Err(BuildError::Unavailable(
            "an advance needs no checkpoint".into(),
        ))
    }
}

/// What one poll of a lane needs from local state, copied out of one short-lived committed
/// view.
#[derive(Default)]
struct Local {
    /// Exact compiled profiles active for admission of the next committed block.
    profiles: Option<SccpChainProfilesV1>,
    /// The installed light client of the lane's network.
    light_client: Option<SccpLightClientV1>,
    /// Its newest signing sets, for a builder that needs them.
    sets: Vec<SccpLcConsensusSetV1>,
    /// Whether that light client's newest signing set is beyond its weak-subjectivity bound at
    /// the latest committed block time, the time admission checks advances against.
    aged: bool,
    /// An ended generation still needs this destination to finalize beyond its deadline.
    l5_lagging: bool,
}

/// The node services a lane uses. Both calls block and run on blocking workers only.
trait KeeperHost: Send + Sync + 'static {
    /// Read what a poll of `network` needs. An implementation holds a state view only inside
    /// this call, never across the network I/O that follows.
    fn local(&self, network: SccpNetworkV1) -> Local;

    /// Quote, sign with the keeper key as its account and enqueue `advance`, fee-exempt on
    /// success (§4.19).
    ///
    /// # Errors
    ///
    /// When building, quoting, signing, admission or enqueueing fails.
    fn submit(
        &self,
        profiles: &SccpChainProfilesV1,
        advance: AdvanceSccpLightClientV1,
    ) -> eyre::Result<()>;
}

/// The node's [`KeeperHost`]: committed state, the local queue and the keeper key.
struct NodeHost {
    /// Committed state.
    state: Arc<State>,
    /// Local transaction queue.
    queue: Arc<Queue>,
    /// The node's Ed25519 keeper key; its account is neither registered nor funded.
    key: KeyPair,
    /// Fair bounded generation/revision scans, independent per route.
    l5_cursors: parking_lot::Mutex<[l5::Cursor; ROUTES.len()]>,
}

/// Return whether any route of the source chain `chain` lags. `lagging` runs for every route of
/// the chain, so each moves its own scan whatever the others found.
fn any_route_lagging(
    cursors: &mut [l5::Cursor; ROUTES.len()],
    chain: SccpNetworkV1,
    mut lagging: impl FnMut(SccpNetworkV1, &mut l5::Cursor) -> bool,
) -> bool {
    ROUTES
        .into_iter()
        .zip(cursors)
        .filter(|(route, _)| route.source_chain() == chain)
        .fold(false, |any, (route, cursor)| lagging(route, cursor) | any)
}

impl KeeperHost for NodeHost {
    fn local(&self, network: SccpNetworkV1) -> Local {
        let view = self.state.view();
        let world = view.world();
        if view.height() == 0 || store::parameters::get(world).is_none() {
            return Local::default();
        }
        let light_client = store::light_clients::get(world, &network).copied();
        // An advance of Solana is signed by the newest set or, after a handover, the one before.
        let sets = light_client
            .filter(|_| network.is_solana())
            .map(|light_client| light_client.head.latest_set_id)
            .into_iter()
            .flat_map(|newest| newest.saturating_sub(1)..=newest)
            .filter_map(|set_id| store::light_client_sets::get(world, &(network, set_id)))
            .map(|set| SccpLcConsensusSetV1 {
                set_id: set.set_id,
                valid_from_source_height: set.valid_from_source_height,
                superseded_at_source_ms: set.superseded_at_source_ms,
                set_bytes: set.bytes().to_vec(),
            })
            .collect();
        let profiles = u64::try_from(view.height())
            .ok()
            .and_then(|height| height.checked_add(1))
            .and_then(|height| admission_profiles(world, height).ok());
        let aged = light_client.is_some()
            && profiles.as_ref().is_some_and(|profiles| {
                iroha_sccp::light_client::is_aged_with_profiles(
                    profiles,
                    &WorldLightClientView(world),
                    network,
                    view.query_ledger_time_ms(),
                ) == Ok(true)
            });
        let l5_lagging = light_client.is_some_and(|client| {
            // An idle Taira makes no blocks, so its ledger time can stand still while the
            // source chain finalizes the deadline.
            let now_ms = wall_clock_ms();
            any_route_lagging(&mut self.l5_cursors.lock(), network, |route, cursor| {
                cursor.lagging(
                    world,
                    route,
                    client.head.latest_finalized.source_time_ms,
                    now_ms,
                )
            })
        });
        Local {
            profiles,
            light_client,
            sets,
            aged,
            l5_lagging,
        }
    }

    fn submit(
        &self,
        profiles: &SccpChainProfilesV1,
        advance: AdvanceSccpLightClientV1,
    ) -> eyre::Result<()> {
        let creation_time_ms = wall_clock_ms();
        {
            let view = self.state.view();
            let height = u64::try_from(view.height())?
                .checked_add(1)
                .ok_or_else(|| eyre::eyre!("keeper admission height overflows"))?;
            let world = view.world();
            let current = store::light_clients::get(world, &advance.network)
                .ok_or_else(|| eyre::eyre!("the light client is no longer installed"))?;
            eyre::ensure!(
                advance.expected_state_hash == Some(current.state_hash),
                "another keeper or committed update changed the original build state"
            );
            eyre::ensure!(
                admission_profiles(world, height)? == *profiles,
                "the original build profile changed before admission"
            );
            eyre::ensure!(
                current.frozen.is_none()
                    && !iroha_sccp::light_client::is_aged_with_profiles(
                        profiles,
                        &WorldLightClientView(world),
                        advance.network,
                        view.query_ledger_time_ms()
                    )?,
                "the light client now requires recovery"
            );
            let authority = AccountId::new(self.key.public_key().clone());
            // Pre-verify at the time admission will use for the block that carries this
            // transaction: the later of the committed tip and just after its creation time.
            let carrier_time_ms = admission::carrier_time_ms(
                admission::SccpAdmissionView::committed_time_ms(&view),
                creation_time_ms,
            );
            if let Err(error) = preverify_keeper_advance(
                world,
                &view,
                height,
                carrier_time_ms,
                &advance,
                &authority,
            ) {
                if !error.source_data_rejected {
                    return Err(error.into());
                }
                return Err(RejectedSourceAdvance(error).into());
            }
        }
        submit_transaction_at(
            &self.state,
            &self.queue,
            &self.key,
            InstructionBox::from(advance),
            creation_time_ms,
        )
    }
}

/// Completed original-state verification refusal of the endpoint's exact advance bytes.
/// State/profile races and unfinished local resource attempts never use this marker.
#[derive(Debug)]
struct RejectedSourceAdvance(
    iroha_core::smartcontracts::isi::sccp::admission::SccpAdmissionRejectV1,
);
impl std::fmt::Display for RejectedSourceAdvance {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}
impl std::error::Error for RejectedSourceAdvance {}

/// Quote, sign with the keeper `key` as its own account and enqueue one transaction carrying
/// `instruction`.
///
/// The keeper key's account is neither registered nor funded, so the transaction is submitted
/// only when it is quoted fee-exempt (§4.19). It enters the queue as this node's own keeper
/// submission ([`Queue::push_local_keeper_with_state`]).
#[cfg(test)]
fn submit_transaction(
    state: &State,
    queue: &Queue,
    key: &KeyPair,
    instruction: InstructionBox,
) -> eyre::Result<()> {
    submit_transaction_at(state, queue, key, instruction, wall_clock_ms())
}

/// Submit against the wall-clock sample used for the keeper's local due decision.
fn submit_transaction_at(
    state: &State,
    queue: &Queue,
    key: &KeyPair,
    instruction: InstructionBox,
    creation_time_ms: u64,
) -> eyre::Result<()> {
    submit_transaction_if(state, queue, key, instruction, creation_time_ms, || Ok(()))
}

/// A watch poll may be cancelled while routing, quoting or signing. Check
/// its original control immediately before handing the transaction to the queue.
fn submit_transaction_if(
    state: &State,
    queue: &Queue,
    key: &KeyPair,
    instruction: InstructionBox,
    creation_time_ms: u64,
    before_enqueue: impl FnOnce() -> eyre::Result<()>,
) -> eyre::Result<()> {
    let authority = AccountId::new(key.public_key().clone());
    let mut payload = TransactionBuilder::new(
        *state.network_id_ref(),
        authority,
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([instruction])
    .into_payload()
    .wrap_err("build SCCP transaction")?;
    payload.creation_time_ms = creation_time_ms;
    let route = queue
        .route_payload_plan_with_state(&payload, state)
        .wrap_err("route SCCP transaction")?;
    let iroha_core::queue::RoutingPlan::Single(route) = route else {
        eyre::bail!("SCCP submission requires one resolved route");
    };
    // Routing and quoting are separate finite observations. If publication moved
    // between them, defer this poll; never spin while retaining a keeper worker.
    let quote_view = state
        .try_view_once()
        .wrap_err("SCCP fee-quote snapshot is unavailable")?;
    let sccp_committed_time_ms =
        iroha_core::smartcontracts::isi::sccp::hold::committed_time_ms(&quote_view)
            .map_err(|error| eyre::eyre!("fee quote has invalid committed time: {error:?}"))?;
    let observation_time_ms = sccp_committed_time_ms.unwrap_or(0);
    let next_block_height = u64::try_from(quote_view.height())?
        .checked_add(1)
        .ok_or_else(|| eyre::eyre!("fee quote committed height overflow"))?;
    let witness = iroha_data_model::account::AuthorityWitness::try_from_key(key.public_key())
        .map_err(|error| eyre::eyre!("SCCP keeper key is malformed: {error:?}"))?;
    let quote = {
        quote_nexus_fee_admission_draft(
            quote_view.world(),
            quote_view.nexus(),
            quote_view.pipeline(),
            &quote_view.zk().gas,
            &payload,
            &witness,
            observation_time_ms,
            sccp_committed_time_ms,
            next_block_height,
            Some(route.route.dataspace_id),
        )
    }
    .map_err(|error| eyre::eyre!("quote SCCP transaction: {error:?}"))?;
    drop(quote_view);
    eyre::ensure!(
        quote.quote.charges.is_empty(),
        "the SCCP keeper submits only fee-exempt transactions"
    );
    payload.fee_payment = quote.recommended_intent;
    let transaction = TransactionBuilder::from_payload(payload)
        .wrap_err("rebuild quoted SCCP transaction")?
        .try_sign(key.private_key())
        .map_err(|error| eyre::eyre!("sign SCCP transaction: {error:?}"))?;
    let accepted = {
        let parameters = state.transaction_admission_parameters();
        crate::accept_internal_transaction(transaction, state.network_id_ref(), &parameters)
    }
    .wrap_err("accept SCCP transaction")?;
    before_enqueue()?;
    // The keeper's own submissions: forgery evidence skips the pairing bucket that remote
    // floods share, so forgers cannot delay it (§4.9 ingress).
    queue
        .push_local_keeper_with_state(accepted, state)
        .map(|_| ())
        .map_err(|failure| eyre::eyre!("enqueue SCCP transaction: {}", failure.err))
}

/// What a lane does with one reading of local state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The committed profile cannot be resolved; retry after an operator upgrade.
    Unavailable,
    /// SCCP absent, or no installed light client: nothing to do.
    Idle,
    /// The light client cannot be advanced until a Parliament `InitializeLightClient`
    /// re-seeds it, so no RPC is spent on it.
    Recovery(Recovery),
    /// The head is newer than the staleness bound and observed L5 deadlines are covered.
    Fresh,
    /// The head is stale or needed for destination progress: build and submit an advance.
    Advance,
}

/// Why a light client needs Parliament recovery (§4.13.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Recovery {
    /// The light client is frozen.
    Frozen,
    /// Its newest signing set is beyond the weak-subjectivity bound.
    Aged,
}

/// How one poll of a lane ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Poll {
    /// It needed no RPC or submitted an advance.
    Done,
    /// TON has no newer key block yet. That is healthy, but asking at the full rate for the
    /// rest of a validator round would only cost the endpoints.
    Waiting,
    /// It could not do what the light client needs.
    Failed,
}

/// Decide one poll from `local` at wall-clock time `now_ms`.
fn decide(config: &SccpLightClientKeeper, local: &Local, now_ms: u64) -> Step {
    let Some(light_client) = &local.light_client else {
        return Step::Idle;
    };
    if local.profiles.is_none() {
        return Step::Unavailable;
    }
    if light_client.is_frozen() {
        return Step::Recovery(Recovery::Frozen);
    }
    if local.aged {
        return Step::Recovery(Recovery::Aged);
    }
    if local.l5_lagging || is_stale(config, light_client, now_ms) {
        Step::Advance
    } else {
        Step::Fresh
    }
}

/// One lane's schedule.
///
/// After a poll that needed no RPC or submitted an advance, the next poll comes
/// `poll_interval` later plus up to a quarter of that as jitter. Each consecutive failed poll
/// doubles the base wait, up to `2^MAX_BACKOFF_DOUBLINGS × poll_interval`, and each consecutive
/// waiting one up to `2^MAX_WAITING_DOUBLINGS × poll_interval`. Jitter is a fixed function of the
/// seed and the number of draws, so tests are deterministic and lanes and validators with
/// different seeds drift apart.
#[derive(Debug, Clone)]
struct Cadence {
    interval: Duration,
    seed: u64,
    failures: u32,
    draws: u64,
}

impl Cadence {
    /// A schedule of `interval` with jitter seeded by `seed`.
    fn new(interval: Duration, seed: u64) -> Self {
        Self {
            interval,
            seed,
            failures: 0,
            draws: 0,
        }
    }

    /// Wait before the first poll: up to a quarter of the interval, so lanes and validators do
    /// not start in lockstep.
    fn first(&mut self) -> Duration {
        self.jitter(self.interval / 4)
    }

    /// Wait after a poll that needed no RPC or submitted an advance; resets the backoff.
    fn after_success(&mut self) -> Duration {
        self.failures = 0;
        self.next()
    }

    /// Wait after a failed or overrun poll; doubles the base wait up to the cap.
    fn after_failure(&mut self) -> Duration {
        self.failures = self.failures.saturating_add(1);
        self.next()
    }

    /// Wait after a poll that found nothing new yet. It backs off less than a failure, so that
    /// the event is noticed soon and failures after it start from a short wait.
    fn after_waiting(&mut self) -> Duration {
        self.failures = self.failures.saturating_add(1).min(MAX_WAITING_DOUBLINGS);
        self.next()
    }

    /// Consecutive failed polls.
    #[cfg(test)]
    fn failures(&self) -> u32 {
        self.failures
    }

    /// The base wait of the current failure count.
    fn base(&self) -> Duration {
        self.interval
            .saturating_mul(1_u32 << self.failures.min(MAX_BACKOFF_DOUBLINGS))
    }

    fn next(&mut self) -> Duration {
        let base = self.base();
        base.saturating_add(self.jitter(base / 4))
    }

    /// A draw in `[0, span]`.
    fn jitter(&mut self, span: Duration) -> Duration {
        self.draws = self.draws.wrapping_add(1);
        let span = u64::try_from(span.as_nanos()).unwrap_or(u64::MAX);
        if span == 0 {
            return Duration::ZERO;
        }
        let draw = splitmix64(self.seed ^ self.draws.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        Duration::from_nanos(draw % span.saturating_add(1))
    }
}

/// `SplitMix64` finalizer: a fixed, platform-independent mixing function.
fn splitmix64(seed: u64) -> u64 {
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The jitter seed of `network`'s lane on a node with `seed`.
fn lane_seed(seed: u64, network: SccpNetworkV1) -> u64 {
    let mut bytes = seed.to_le_bytes().to_vec();
    bytes.extend_from_slice(network.profile_key().as_bytes());
    endpoint_seed(&bytes)
}

/// An advance with the source selection it was built from.
type Built = (SccpLcAdvanceBytesV1, usize);

/// A build result as it comes back from its blocking worker.
type BuildJob = JoinHandle<thread::Result<Result<Built, BuildError>>>;

/// One network: its advance source, poll budget and schedule.
struct Lane {
    network: SccpNetworkV1,
    source: Arc<dyn AdvanceSource>,
    /// Shared with the source's transports, which stop at its deadline.
    budget: PollBudget,
    cadence: Cadence,
    /// A build that overran its poll and still runs on its blocking worker.
    overrun: Option<BuildJob>,
    /// State hash of the light client last reported as needing recovery.
    reported_recovery: Option<[u8; 32]>,
}

impl Lane {
    /// A lane of `network` building with `source`, whose transports carry `budget`.
    fn new(
        network: SccpNetworkV1,
        source: Arc<dyn AdvanceSource>,
        budget: PollBudget,
        cadence: Cadence,
    ) -> Self {
        Self {
            network,
            source,
            budget,
            cadence,
            overrun: None,
            reported_recovery: None,
        }
    }

    /// The lane's network.
    #[cfg(test)]
    fn network(&self) -> SccpNetworkV1 {
        self.network
    }

    /// Poll once.
    async fn poll<H: KeeperHost>(
        &mut self,
        host: &Arc<H>,
        config: &Arc<SccpLightClientKeeper>,
    ) -> Poll {
        let network = self.network;
        let profile = network.profile_key();
        if let Some(job) = self.overrun.take() {
            if !job.is_finished() {
                iroha_logger::warn!(
                    network = profile,
                    "SCCP keeper: the previous poll still runs past its budget; skipping this poll"
                );
                self.overrun = Some(job);
                return Poll::Failed;
            }
            // Its advance is of an older head, and its sources are too slow to be asked first.
            if let Ok(Ok((_, selection))) = recover_joined(job.await) {
                self.source.select(selection + 1);
            }
        }
        let now_ms = wall_clock_ms();
        let read = {
            let host = Arc::clone(host);
            join_recoverable(spawn_blocking_recoverable(move || host.local(network))).await
        };
        let local = match read {
            Ok(local) => local,
            Err(_panic) => {
                iroha_logger::error!(
                    network = profile,
                    "SCCP keeper: reading local state panicked"
                );
                return Poll::Failed;
            }
        };
        let step = decide(config, &local, now_ms);
        health::Health::Recovery(network, matches!(step, Step::Recovery(_))).report();
        match step {
            Step::Unavailable => {
                iroha_logger::warn!(
                    network = profile,
                    "SCCP keeper: the committed light-client profile is unavailable"
                );
                return Poll::Failed;
            }
            Step::Idle | Step::Fresh => {
                self.reported_recovery = None;
                return Poll::Done;
            }
            Step::Recovery(reason) => {
                let state_hash = local
                    .light_client
                    .map(|light_client| light_client.state_hash);
                if self.reported_recovery != state_hash {
                    self.reported_recovery = state_hash;
                    iroha_logger::warn!(
                        network = profile,
                        ?reason,
                        health = "sccp_keeper_needs_recovery",
                        "SCCP keeper: the light client is frozen or aged out of its weak-subjectivity \
                         window and is not advanced until a Parliament InitializeLightClient re-seeds it"
                    );
                }
                return Poll::Done;
            }
            Step::Advance => {}
        }
        let Some(light_client) = local.light_client else {
            return Poll::Done;
        };
        let Some(profiles) = local.profiles else {
            return Poll::Failed;
        };
        if network.is_solana() && handover_overdue(&profiles.solana_testnet, &light_client) {
            iroha_logger::warn!(
                network = profile,
                epoch = light_client.head.latest_set_id,
                health = "sccp_keeper_handover_overdue",
                "SCCP keeper: most of this Solana epoch has passed, and the light client does not \
                 know the next validators. Record them on Solana, or it will need a new bootstrap"
            );
        }
        let built = self
            .build(
                &profiles,
                StoredLightClient {
                    light_client,
                    sets: local.sets,
                },
                advance_budget(config, &light_client),
                config.poll_budget,
            )
            .await;
        let (advance, selection) = match built {
            Ok(built) => built,
            Err(poll) => return poll,
        };
        if !fits_advance_bound(config, network, &advance) {
            return Poll::Failed;
        }
        let instruction = AdvanceSccpLightClientV1 {
            network,
            expected_state_hash: Some(light_client.state_hash),
            advance,
        };
        let submitted = {
            let host = Arc::clone(host);
            join_recoverable(spawn_blocking_recoverable(move || {
                host.submit(&profiles, instruction)
            }))
            .await
        };
        match submitted {
            Ok(Ok(())) => Poll::Done,
            Ok(Err(error)) => {
                if error.is::<RejectedSourceAdvance>() {
                    self.source.select(selection + 1);
                }
                iroha_logger::warn!(
                    ?error,
                    network = profile,
                    "SCCP keeper: submitting an advance failed"
                );
                Poll::Failed
            }
            Err(_panic) => {
                iroha_logger::error!(
                    network = profile,
                    "SCCP keeper: submitting an advance panicked"
                );
                Poll::Failed
            }
        }
    }

    /// Build an advance of `stored`, stepped to `advance_budget`, on a blocking worker
    /// under the lane's poll budget. Returns it with the source selection it was built from, or
    /// how the poll ends without one.
    ///
    /// The worker owns only the source and plain values, never a state view. A build that has
    /// not returned after 5/4 × `poll_budget` is kept as the lane's overrun and counts as
    /// failed. After every build that did not succeed in time the next starts from another
    /// source selection ([`Attempt`]). No reason is exempt: an endpoint can serve valid data the
    /// light client already has, answer each request just in time and never finish a build, or
    /// send what a builder panics on.
    async fn build(
        &mut self,
        profiles: &SccpChainProfilesV1,
        stored: StoredLightClient,
        advance_budget: AdvanceBudgetV1,
        poll_budget: Duration,
    ) -> Result<Built, Poll> {
        let profile = self.network.profile_key();
        let source = Arc::clone(&self.source);
        let budget = self.budget.clone();
        let light_client = stored.light_client;
        let profiles = *profiles;
        let mut job: BuildJob = spawn_blocking_recoverable(move || {
            let _poll = budget.start(poll_budget);
            let attempt = Attempt::start(source.as_ref());
            let advance = source.advance(&profiles, &stored, advance_budget)?;
            Ok((advance, attempt.succeed()))
        });
        let overdue = poll_budget.saturating_add(poll_budget / 4);
        let joined = match tokio::time::timeout(overdue, &mut job).await {
            Ok(joined) => joined,
            Err(_elapsed) => {
                iroha_logger::warn!(
                    network = profile,
                    ?poll_budget,
                    "SCCP keeper: building an advance overran its poll budget"
                );
                self.overrun = Some(job);
                return Err(Poll::Failed);
            }
        };
        match recover_joined(joined) {
            Ok(Ok(built)) => Ok(built),
            Ok(Err(BuildError::UpToDate(detail)))
                if awaits_key_block(&light_client, wall_clock_ms()) =>
            {
                iroha_logger::debug!(
                    %detail,
                    network = profile,
                    "SCCP keeper: waiting for the next TON key block"
                );
                Err(Poll::Waiting)
            }
            Ok(Err(error)) => {
                iroha_logger::warn!(
                    %error,
                    network = profile,
                    "SCCP keeper: building an advance failed"
                );
                Err(Poll::Failed)
            }
            Err(_panic) => {
                iroha_logger::error!(
                    network = profile,
                    "SCCP keeper: building an advance panicked"
                );
                Err(Poll::Failed)
            }
        }
    }
}

/// One build of a source. Unless it succeeds, also when it panics, the source moves to the
/// selection after the one the build started from, or stays where the build's own requests moved
/// it past endpoints that failed.
struct Attempt<'a> {
    source: &'a dyn AdvanceSource,
    selection: usize,
    succeeded: bool,
}

impl<'a> Attempt<'a> {
    fn start(source: &'a dyn AdvanceSource) -> Self {
        Self {
            selection: source.selection(),
            source,
            succeeded: false,
        }
    }

    /// Keep the source where it is, and return the selection the build started from.
    fn succeed(mut self) -> usize {
        self.succeeded = true;
        self.selection
    }
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if !self.succeeded && self.source.selection() == self.selection {
            self.source.select(self.selection + 1);
        }
    }
}

/// Build the lanes on a blocking worker of the current Tokio runtime.
///
/// The HTTP transports own blocking `reqwest` clients. Building one starts the client's
/// internal runtime thread and blocks until it runs, which must never happen on an async
/// worker thread: debug builds panic there and release builds block the worker. A panic while
/// building leaves the keeper without lanes, because the node never aborts over SCCP.
async fn build(config: Arc<SccpLightClientKeeper>, seed: u64) -> Vec<Lane> {
    match join_recoverable(spawn_blocking_recoverable(move || {
        build_lanes(&config, seed)
    }))
    .await
    {
        Ok(lanes) => lanes,
        Err(_panic) => {
            for network in CHAINS {
                health::Health::Poll(network, health::Duty::Advance, false).report();
            }
            iroha_logger::error!(
                "SCCP keeper: building the endpoint clients panicked; the keeper stays idle"
            );
            Vec::new()
        }
    }
}

/// One lane per network whose endpoints are usable. `seed` (derived from the peer id) seeds
/// the starting endpoints, the failover jitter and the lanes' schedules.
///
/// Blocks while the HTTP clients start, so async callers use [`build`].
fn build_lanes(config: &SccpLightClientKeeper, seed: u64) -> Vec<Lane> {
    let mut lanes = Vec::new();
    for network in CHAINS {
        let budget = PollBudget::new();
        match build_source(config, network, seed, &budget) {
            Ok(source) => lanes.push(Lane::new(
                network,
                source,
                budget,
                Cadence::new(config.poll_interval, lane_seed(seed, network)),
            )),
            Err(error) => {
                health::Health::Poll(network, health::Duty::Advance, false).report();
                iroha_logger::warn!(
                    %error,
                    network = network.profile_key(),
                    "SCCP keeper: the endpoints are unusable; this network is not kept"
                );
            }
        }
    }
    lanes
}

/// The advance builder of `network` over the keeper's endpoints, every transport bounded by
/// `budget`.
fn build_source(
    config: &SccpLightClientKeeper,
    network: SccpNetworkV1,
    seed: u64,
    budget: &PollBudget,
) -> Result<Arc<dyn AdvanceSource>, String> {
    let http = |kind| {
        HttpTransport::from_keeper_config(config, kind, seed)
            .map(|transport| transport.with_budget(budget.clone()))
            .map_err(|error| error.to_string())
    };
    // Transports are created even before SCCP exists. This initial profile cannot be used:
    // AdvanceSource replaces it under the same lock with the committed per-poll profile.
    let inert = SccpChainProfilesV1::genesis();
    Ok(match network {
        SccpNetworkV1::EthereumMainnet | SccpNetworkV1::EthereumSepolia => {
            let missing = || format!("{} has no endpoint list", network.profile_key());
            Arc::new(parking_lot::Mutex::new(EthereumBuilder::new(
                *inert
                    .ethereum_for(network)
                    .ok_or("missing Ethereum profile")?,
                BeaconClient::new(http(
                    HttpEndpointKind::beacon(network).ok_or_else(missing)?,
                )?),
                EvmClient::new(http(HttpEndpointKind::evm(network).ok_or_else(missing)?)?),
            )))
        }
        SccpNetworkV1::BscMainnet => Arc::new(parking_lot::Mutex::new(BscBuilder::new(
            inert.bsc,
            EvmClient::new(http(HttpEndpointKind::Bsc)?),
        ))),
        SccpNetworkV1::TonMainnet | SccpNetworkV1::TonTestnet => {
            Arc::new(parking_lot::Mutex::new(TonBuilder::new(
                *inert.ton_for(network).ok_or("missing TON profile")?,
                LiteClient::from_keeper_config(network, config, seed)
                    .map_err(|error| error.to_string())?
                    .with_budget(budget.clone()),
            )))
        }
        SccpNetworkV1::SolanaTestnet => Arc::new(parking_lot::Mutex::new(
            SolanaBuilder::new(
                inert.solana_testnet,
                SolanaClient::new(http(HttpEndpointKind::SolanaTestnet)?),
            )
            .map_err(|error| error.to_string())?,
        )),
        SccpNetworkV1::SoraTaira | SccpNetworkV1::TonTestnetKusd => {
            return Err(format!("{} is not a source chain", network.profile_key()));
        }
    })
}

/// The budget the builders step an advance of `light_client` to: its
/// `max_updates_per_advance`, and the lower of its `max_advance_bytes` and the keeper's.
fn advance_budget(
    config: &SccpLightClientKeeper,
    light_client: &SccpLightClientV1,
) -> AdvanceBudgetV1 {
    AdvanceBudgetV1::for_params(&light_client.params, config.max_advance_bytes.get())
}

/// Whether a built `advance` fits the configured `max_advance_bytes`. The builders step their
/// advances to this budget; an advance that still exceeds it is dropped with a warning instead
/// of being submitted.
fn fits_advance_bound(
    config: &SccpLightClientKeeper,
    network: SccpNetworkV1,
    advance: &SccpLcAdvanceBytesV1,
) -> bool {
    let max_advance_bytes = config.max_advance_bytes.get();
    let fits = advance.len() <= max_advance_bytes;
    if !fits {
        iroha_logger::warn!(
            network = network.profile_key(),
            advance_bytes = advance.len(),
            max_advance_bytes,
            "SCCP keeper: dropping an advance larger than max_advance_bytes"
        );
    }
    fits
}

/// Whether `light_client` is unfrozen and its head is older than the keeper's staleness bound.
///
/// The age is that of the finalized source block, not of the last advance: an advance that was
/// cut at its item or byte bound leaves an old head, and the next poll has to go on from there.
/// TON advances only with a new key block, whose age says nothing, so there it is the time since
/// the last advance.
fn is_stale(config: &SccpLightClientKeeper, light_client: &SccpLightClientV1, now_ms: u64) -> bool {
    let params = &light_client.params;
    let after = config.advance_after_for(params.ws_bound_ms);
    let after_ms = u64::try_from(after.as_millis()).unwrap_or(u64::MAX);
    let after_ms = match params.network {
        SccpNetworkV1::TonMainnet | SccpNetworkV1::TonTestnet => TON_ADVANCE_AFTER_MS,
        SccpNetworkV1::BscMainnet if config.advance_after.is_none() => {
            after_ms.min(BSC_ADVANCE_AFTER_MS)
        }
        SccpNetworkV1::SolanaTestnet if config.advance_after.is_none() => {
            after_ms.min(SOLANA_ADVANCE_AFTER_MS)
        }
        _ => after_ms,
    };
    let head = &light_client.head;
    let as_of_ms = if params.network.is_ton() {
        head.last_progress_taira_ms
    } else {
        head.latest_finalized
            .source_time_ms
            .min(head.last_progress_taira_ms)
    };
    !light_client.is_frozen() && now_ms.saturating_sub(as_of_ms) >= after_ms
}

/// Whether the head of `light_client` lies in the second half of the last epoch whose validators
/// it knows.
fn handover_overdue(profile: &SolanaChainProfileV1, light_client: &SccpLightClientV1) -> bool {
    let head = &light_client.head;
    profile
        .first_slot(head.latest_set_id)
        .and_then(|first| head.latest_finalized.source_height.checked_sub(first))
        .is_some_and(|slots| slots >= profile.slots_per_epoch / 2)
}

/// Whether `light_client` follows TON and its newest key block is young enough that the chain
/// may not have a newer one yet.
fn awaits_key_block(light_client: &SccpLightClientV1, now_ms: u64) -> bool {
    light_client.params.network.is_ton()
        && now_ms.saturating_sub(light_client.head.latest_finalized.source_time_ms) < TON_ROUND_MS
}

/// Test doubles of a keeper's node and sources.
#[cfg(test)]
mod fakes {
    use std::{
        collections::BTreeMap,
        sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        time::Instant,
    };

    use iroha_data_model::sccp::light_client::{
        SccpLcHeadV1, SccpLcPointV1, SccpLightClientParamsV1,
    };
    use parking_lot::{Condvar, Mutex};

    use super::*;

    /// A light client of `network` whose head last progressed at Taira time
    /// `last_progress_taira_ms`, to a source block of that moment.
    pub(super) fn light_client(
        network: SccpNetworkV1,
        last_progress_taira_ms: u64,
    ) -> SccpLightClientV1 {
        SccpLightClientV1 {
            params: SccpLightClientParamsV1::defaults_for(network).expect("external network"),
            head: SccpLcHeadV1 {
                latest_set_id: 1,
                latest_finalized: SccpLcPointV1 {
                    source_height: 1,
                    block_hash: [1; 32],
                    source_time_ms: last_progress_taira_ms,
                },
                last_progress_taira_ms,
            },
            frozen: None,
            state_hash: [0; 32],
        }
    }

    /// `source` as a lane's advance source.
    pub(super) fn shared<S: AdvanceSource>(source: &Arc<S>) -> Arc<dyn AdvanceSource> {
        let source: Arc<S> = Arc::clone(source);
        source
    }

    /// A keeper configuration with millisecond cadences.
    pub(super) fn fast_config(poll_interval_ms: u64, poll_budget_ms: u64) -> SccpLightClientKeeper {
        SccpLightClientKeeper {
            poll_interval: Duration::from_millis(poll_interval_ms),
            poll_budget: Duration::from_millis(poll_budget_ms),
            ..SccpLightClientKeeper::default()
        }
    }

    #[derive(Default)]
    enum ProfileObservation {
        #[default]
        Genesis,
        Unavailable,
        Current(Box<SccpChainProfilesV1>),
    }

    /// A node whose installed light clients are all stale (head at Taira time 0); it records
    /// reads and submissions per network.
    #[derive(Default)]
    pub(super) struct FakeHost {
        aged: Mutex<BTreeMap<&'static str, bool>>,
        reads: Mutex<BTreeMap<&'static str, usize>>,
        submissions: Mutex<Vec<AdvanceSccpLightClientV1>>,
        refusing: AtomicBool,
        invalid_source: AtomicBool,
        profiles: Mutex<ProfileObservation>,
        /// Source time of every light client's head; its last progress stays at Taira time 0.
        head_ms: AtomicU64,
    }

    impl FakeHost {
        /// Sets the source time of the light clients' heads.
        pub(super) fn set_head_ms(&self, head_ms: u64) {
            self.head_ms.store(head_ms, Ordering::SeqCst);
        }

        /// Replace the committed profile observation, including unavailable versions.
        pub(super) fn set_profiles(&self, profiles: Option<&SccpChainProfilesV1>) {
            *self.profiles.lock() = profiles.map_or(ProfileObservation::Unavailable, |profiles| {
                ProfileObservation::Current(Box::new(*profiles))
            });
        }

        /// Marks the light client of `network` as aged out of its window.
        pub(super) fn set_aged(&self, network: SccpNetworkV1, aged: bool) {
            self.aged.lock().insert(network.profile_key(), aged);
        }

        /// Makes the node refuse (or accept again) every submission.
        pub(super) fn set_invalid_source(&self, invalid: bool) {
            self.invalid_source.store(invalid, Ordering::SeqCst);
        }

        pub(super) fn set_refusing(&self, refusing: bool) {
            self.refusing.store(refusing, Ordering::SeqCst);
        }

        /// Local-state reads of `network` so far.
        pub(super) fn reads(&self, network: SccpNetworkV1) -> usize {
            self.reads
                .lock()
                .get(network.profile_key())
                .copied()
                .unwrap_or(0)
        }

        /// Advances submitted for `network` so far.
        pub(super) fn submissions(&self, network: SccpNetworkV1) -> usize {
            self.submissions
                .lock()
                .iter()
                .filter(|advance| advance.network == network)
                .count()
        }
    }

    impl KeeperHost for FakeHost {
        fn local(&self, network: SccpNetworkV1) -> Local {
            *self.reads.lock().entry(network.profile_key()).or_default() += 1;
            let mut client = light_client(network, 0);
            client.head.latest_finalized.source_time_ms = self.head_ms.load(Ordering::SeqCst);
            Local {
                profiles: match &*self.profiles.lock() {
                    ProfileObservation::Genesis => Some(*SccpChainProfilesV1::genesis()),
                    ProfileObservation::Unavailable => None,
                    ProfileObservation::Current(profiles) => Some(**profiles),
                },
                l5_lagging: false,
                light_client: Some(client),
                sets: Vec::new(),
                aged: self
                    .aged
                    .lock()
                    .get(network.profile_key())
                    .copied()
                    .unwrap_or(false),
            }
        }

        fn submit(
            &self,
            _profiles: &SccpChainProfilesV1,
            advance: AdvanceSccpLightClientV1,
        ) -> eyre::Result<()> {
            if self.invalid_source.load(Ordering::SeqCst) {
                let mut rejected =
                    iroha_core::smartcontracts::isi::sccp::admission::SccpAdmissionRejectV1::new(
                        "invalid original proof",
                    );
                rejected.source_data_rejected = true;
                return Err(RejectedSourceAdvance(rejected).into());
            }
            eyre::ensure!(
                !self.refusing.load(Ordering::SeqCst),
                "the node refuses the advance"
            );
            self.submissions.lock().push(advance);
            Ok(())
        }
    }

    /// A source whose every build blocks until it is opened, ignoring the poll budget like a
    /// hung endpoint would.
    #[derive(Default)]
    pub(super) struct GatedSource {
        open: Mutex<bool>,
        opened: Condvar,
        entered: AtomicUsize,
        selection: AtomicUsize,
    }

    impl GatedSource {
        /// Lets every blocked and later build return.
        pub(super) fn open(&self) {
            *self.open.lock() = true;
            self.opened.notify_all();
        }

        /// Builds started so far.
        pub(super) fn entered(&self) -> usize {
            self.entered.load(Ordering::SeqCst)
        }
    }

    impl AdvanceSource for GatedSource {
        fn advance(
            &self,
            _profiles: &SccpChainProfilesV1,
            _light_client: &StoredLightClient,
            _budget: AdvanceBudgetV1,
        ) -> Result<SccpLcAdvanceBytesV1, BuildError> {
            self.entered.fetch_add(1, Ordering::SeqCst);
            let mut open = self.open.lock();
            while !*open {
                self.opened.wait(&mut open);
            }
            Ok(SccpLcAdvanceBytesV1::new(vec![1]).expect("advance bytes"))
        }

        fn selection(&self) -> usize {
            self.selection.load(Ordering::SeqCst)
        }

        fn select(&self, index: usize) {
            self.selection.store(index, Ordering::SeqCst);
        }
    }

    /// A source that answers at once, successfully or not, and records when it was called, the
    /// budget of each call and the selection it was moved to.
    pub(super) struct ScriptedSource {
        error: Option<fn() -> BuildError>,
        calls: Mutex<Vec<Instant>>,
        budgets: Mutex<Vec<AdvanceBudgetV1>>,
        profiles: Mutex<Vec<SccpChainProfilesV1>>,
        selection: AtomicUsize,
    }

    impl ScriptedSource {
        /// A source whose builds all succeed (`fail == false`) or all fail as unavailable.
        pub(super) fn new(fail: bool) -> Self {
            let unavailable: fn() -> BuildError =
                || BuildError::Unavailable("scripted failure".to_owned());
            Self::scripted(fail.then_some(unavailable))
        }

        /// A source whose builds all fail with `error()`.
        pub(super) fn failing_with(error: fn() -> BuildError) -> Self {
            Self::scripted(Some(error))
        }

        fn scripted(error: Option<fn() -> BuildError>) -> Self {
            Self {
                error,
                calls: Mutex::new(Vec::new()),
                budgets: Mutex::new(Vec::new()),
                profiles: Mutex::new(Vec::new()),
                selection: AtomicUsize::new(0),
            }
        }

        /// When each build was called.
        pub(super) fn calls(&self) -> Vec<Instant> {
            self.calls.lock().clone()
        }

        /// The advance budget of each build.
        pub(super) fn budgets(&self) -> Vec<AdvanceBudgetV1> {
            self.budgets.lock().clone()
        }

        /// Exact profile cuts supplied to each build.
        pub(super) fn profiles(&self) -> Vec<SccpChainProfilesV1> {
            self.profiles.lock().clone()
        }
    }

    impl AdvanceSource for ScriptedSource {
        fn advance(
            &self,
            profiles: &SccpChainProfilesV1,
            _light_client: &StoredLightClient,
            budget: AdvanceBudgetV1,
        ) -> Result<SccpLcAdvanceBytesV1, BuildError> {
            self.calls.lock().push(Instant::now());
            self.budgets.lock().push(budget);
            self.profiles.lock().push(*profiles);
            self.error.map_or_else(
                || Ok(SccpLcAdvanceBytesV1::new(vec![1]).expect("advance bytes")),
                |error| Err(error()),
            )
        }

        fn selection(&self) -> usize {
            self.selection.load(Ordering::SeqCst)
        }

        fn select(&self, index: usize) {
            self.selection.store(index, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;
    use std::{num::NonZeroUsize, path::Path, time::Instant};

    use iroha_config::parameters::actual::Queue as QueueConfig;
    use iroha_config_base::WithOrigin;
    use iroha_core::{
        kura::Kura,
        query::store::LiveQueryStore,
        state::{World, WorldReadOnly},
    };
    use iroha_data_model::sccp::light_client::{SccpLcFreezeReasonV1, SccpLcParliamentFreezeV1};

    use super::{fakes::*, *};

    #[test]
    fn staleness_follows_the_configured_or_derived_bound() {
        let network = SccpNetworkV1::EthereumMainnet;
        let mut config = SccpLightClientKeeper {
            advance_after: Some(Duration::from_secs(10)),
            ..SccpLightClientKeeper::default()
        };
        assert!(!is_stale(&config, &light_client(network, 5_000), 14_000));
        assert!(is_stale(&config, &light_client(network, 5_000), 15_000));
        config.advance_after = None;
        let derived = light_client(network, 0).params.ws_bound_ms / 4;
        assert!(!is_stale(&config, &light_client(network, 0), derived - 1));
        assert!(is_stale(&config, &light_client(network, 0), derived));
    }

    #[test]
    fn a_truncated_advance_is_followed_by_the_next_one() {
        let config = SccpLightClientKeeper::default();
        let now = 10 * BSC_ADVANCE_AFTER_MS;
        // Sixteen steps moved the head two hours on from an outage of half a day.
        let mut behind = light_client(SccpNetworkV1::BscMainnet, now - 1_000);
        behind.head.latest_finalized.source_time_ms = 2 * BSC_ADVANCE_AFTER_MS;
        assert!(is_stale(&config, &behind, now));
        behind.head.latest_finalized.source_time_ms = now - 10_000;
        assert!(!is_stale(&config, &behind, now));
        // A source clock ahead of Taira's cannot postpone the next advance.
        behind.head.latest_finalized.source_time_ms = now + BSC_ADVANCE_AFTER_MS;
        assert!(is_stale(
            &config,
            &behind,
            now - 1_000 + BSC_ADVANCE_AFTER_MS
        ));
        // The newest TON key block is hours old as a rule.
        let mut ton = light_client(SccpNetworkV1::TonMainnet, now - 1_000);
        ton.head.latest_finalized.source_time_ms = 1;
        assert!(!is_stale(&config, &ton, now));
    }

    #[test]
    fn bsc_light_clients_advance_before_a_full_batch_of_set_changes() {
        let mut config = SccpLightClientKeeper::default();
        let bsc = light_client(SccpNetworkV1::BscMainnet, 0);
        assert!(!is_stale(&config, &bsc, BSC_ADVANCE_AFTER_MS - 1));
        assert!(is_stale(&config, &bsc, BSC_ADVANCE_AFTER_MS));
        // A tighter bound and an explicit interval both win.
        let mut tight = bsc;
        tight.params.ws_bound_ms = 4_000;
        assert!(is_stale(&config, &tight, 1_000));
        config.advance_after = Some(Duration::from_millis(2 * BSC_ADVANCE_AFTER_MS));
        assert!(!is_stale(&config, &bsc, 2 * BSC_ADVANCE_AFTER_MS - 1));
        assert!(is_stale(&config, &bsc, 2 * BSC_ADVANCE_AFTER_MS));
    }

    #[test]
    fn solana_light_clients_advance_many_times_per_epoch() {
        let mut config = SccpLightClientKeeper::default();
        let solana = light_client(SccpNetworkV1::SolanaTestnet, 0);
        assert!(!is_stale(&config, &solana, SOLANA_ADVANCE_AFTER_MS - 1));
        assert!(is_stale(&config, &solana, SOLANA_ADVANCE_AFTER_MS));
        config.advance_after = Some(Duration::from_secs(60));
        assert!(is_stale(&config, &solana, 60_000));
    }

    #[test]
    fn a_missing_solana_handover_is_noticed_in_the_middle_of_the_epoch() {
        let profile = SccpChainProfilesV1::genesis().solana_testnet;
        let mut solana = light_client(SccpNetworkV1::SolanaTestnet, 0);
        solana.head.latest_set_id = 1_130;
        let first = profile.first_slot(1_130).expect("regular epoch");
        let mut overdue = |slot| {
            solana.head.latest_finalized.source_height = slot;
            handover_overdue(&profile, &solana)
        };
        assert!(!overdue(first + 215_999));
        assert!(overdue(first + 216_000));
        assert!(!overdue(first - 1), "the next set is known already");
    }

    #[test]
    fn each_ethereum_lane_keeps_its_own_chain_when_it_adopts_a_profile() {
        let config = SccpLightClientKeeper::default();
        let mut profiles = *SccpChainProfilesV1::genesis();
        let compiled = iroha_sccp::light_client::profile::SccpLcProfileCatalogV1::compiled();
        profiles.ethereum = compiled.ethereum[1];
        for network in [
            SccpNetworkV1::EthereumMainnet,
            SccpNetworkV1::EthereumSepolia,
        ] {
            assert!(build_source(&config, network, 0, &PollBudget::default()).is_ok());
            let transport = |kind: Option<HttpEndpointKind>| {
                HttpTransport::from_keeper_config(&config, kind.expect("listed"), 0)
                    .expect("compiled endpoints")
            };
            let mut builder = EthereumBuilder::new(
                *SccpChainProfilesV1::genesis()
                    .ethereum_for(network)
                    .expect("an Ethereum chain"),
                BeaconClient::new(transport(HttpEndpointKind::beacon(network))),
                EvmClient::new(transport(HttpEndpointKind::evm(network))),
            );
            builder.adopt(&profiles).expect("compiled");
            assert_eq!(builder.network(), network);
        }
    }

    #[test]
    fn a_stored_light_client_shows_its_builder_the_copied_sets() {
        let set = SccpLcConsensusSetV1 {
            set_id: 1,
            valid_from_source_height: 2,
            superseded_at_source_ms: None,
            set_bytes: vec![3],
        };
        let stored = StoredLightClient {
            light_client: light_client(SccpNetworkV1::SolanaTestnet, 5),
            sets: vec![set.clone()],
        };
        assert_eq!(stored.sets().expect("sets"), [set]);
        assert_eq!(
            stored.light_client().expect("light client"),
            stored.light_client
        );
        assert!(stored.checkpoint_covering(1).is_err());
    }

    #[test]
    fn ton_light_clients_are_polled_hourly() {
        let config = SccpLightClientKeeper::default();
        let ton = light_client(SccpNetworkV1::TonMainnet, 0);
        assert!(!is_stale(&config, &ton, TON_ADVANCE_AFTER_MS - 1));
        assert!(is_stale(&config, &ton, TON_ADVANCE_AFTER_MS));
    }

    #[test]
    fn advances_above_max_advance_bytes_are_dropped() {
        let config = SccpLightClientKeeper {
            max_advance_bytes: NonZeroUsize::new(4).expect("nonzero bound"),
            ..SccpLightClientKeeper::default()
        };
        let advance = |len: usize| SccpLcAdvanceBytesV1::new(vec![0; len]).expect("advance bytes");
        let network = SccpNetworkV1::EthereumMainnet;
        assert!(fits_advance_bound(&config, network, &advance(1)));
        assert!(fits_advance_bound(&config, network, &advance(4)));
        assert!(!fits_advance_bound(&config, network, &advance(5)));
        let default = SccpLightClientKeeper::default();
        let bound = default.max_advance_bytes.get();
        assert!(fits_advance_bound(&default, network, &advance(bound)));
        assert!(!fits_advance_bound(&default, network, &advance(bound + 1)));
    }

    #[test]
    fn advances_are_stepped_to_the_keeper_byte_bound() {
        let network = SccpNetworkV1::EthereumMainnet;
        let mut config = SccpLightClientKeeper::default();
        let budget = advance_budget(&config, &light_client(network, 0));
        assert_eq!(budget.max_items, 16);
        assert_eq!(budget.max_bytes, 524_288);
        config.max_advance_bytes = NonZeroUsize::new(usize::MAX).expect("nonzero bound");
        let mut wide = light_client(network, 0);
        wide.params.max_advance_bytes = 300_000;
        wide.params.max_updates_per_advance = 4;
        let budget = advance_budget(&config, &wide);
        assert_eq!(budget.max_items, 4);
        assert_eq!(budget.max_bytes, 300_000);
    }

    #[test]
    fn decisions_skip_idle_fresh_and_unrecoverable_light_clients() {
        let config = SccpLightClientKeeper::default();
        let network = SccpNetworkV1::EthereumMainnet;
        let bound = config.advance_after_for(light_client(network, 0).params.ws_bound_ms);
        let stale_at = u64::try_from(bound.as_millis()).expect("bound fits");
        let local = |light_client: Option<SccpLightClientV1>, aged: bool| Local {
            profiles: Some(*SccpChainProfilesV1::genesis()),
            light_client,
            sets: Vec::new(),
            aged,
            l5_lagging: false,
        };
        let stale = Some(light_client(network, 0));
        assert_eq!(decide(&config, &Local::default(), stale_at), Step::Idle);
        assert_eq!(decide(&config, &local(None, true), stale_at), Step::Idle);
        assert_eq!(
            decide(&config, &local(stale, false), stale_at - 1),
            Step::Fresh
        );
        let mut unavailable = local(stale, false);
        unavailable.profiles = None;
        assert_eq!(decide(&config, &unavailable, stale_at), Step::Unavailable);
        let mut urgency = local(stale, false);
        urgency.l5_lagging = true;
        assert_eq!(decide(&config, &urgency, 0), Step::Advance);
        urgency.aged = true;
        assert_eq!(decide(&config, &urgency, 0), Step::Recovery(Recovery::Aged));
        // A stale light client is advanced without any registered key of this node.
        assert_eq!(
            decide(&config, &local(stale, false), stale_at),
            Step::Advance
        );
        assert_eq!(
            decide(&config, &local(stale, true), stale_at),
            Step::Recovery(Recovery::Aged)
        );
        let mut frozen = light_client(network, 0);
        frozen.frozen = Some(SccpLcFreezeReasonV1::Parliament(SccpLcParliamentFreezeV1 {
            proposal_id: [3; 32],
        }));
        assert_eq!(
            decide(&config, &local(Some(frozen), false), stale_at),
            Step::Recovery(Recovery::Frozen)
        );
    }

    #[test]
    fn cadence_backs_off_per_failure_with_bounded_jitter() {
        let interval = Duration::from_secs(60);
        let mut cadence = Cadence::new(interval, 42);
        let first = cadence.first();
        assert!(first <= interval / 4, "{first:?}");
        let within = |wait: Duration, base: Duration| wait >= base && wait <= base + base / 4;
        let success = cadence.after_success();
        assert!(within(success, interval), "{success:?}");
        for doublings in 1..=MAX_BACKOFF_DOUBLINGS {
            let wait = cadence.after_failure();
            assert_eq!(cadence.failures(), doublings);
            assert!(
                within(wait, interval * (1 << doublings)),
                "{doublings}: {wait:?}"
            );
        }
        let cap = interval * (1 << MAX_BACKOFF_DOUBLINGS);
        for _ in 0..5 {
            let wait = cadence.after_failure();
            assert!(within(wait, cap), "capped: {wait:?}");
        }
        // Waiting for the source chain never slows a lane like that, and ends a backoff.
        let waiting = interval * (1 << MAX_WAITING_DOUBLINGS);
        for _ in 0..3 {
            let wait = cadence.after_waiting();
            assert!(within(wait, waiting), "{wait:?}");
        }
        let reset = cadence.after_success();
        assert_eq!(cadence.failures(), 0);
        assert!(within(reset, interval), "{reset:?}");
        for doublings in 1..=MAX_WAITING_DOUBLINGS + 2 {
            let wait = cadence.after_waiting();
            let base = interval * (1 << doublings.min(MAX_WAITING_DOUBLINGS));
            assert!(within(wait, base), "{doublings}: {wait:?}");
        }
    }

    #[test]
    fn a_build_that_does_not_succeed_leaves_its_sources() {
        let source = ScriptedSource::new(false);
        source.select(4);
        assert_eq!(Attempt::start(&source).succeed(), 4);
        assert_eq!(source.selection(), 4);
        drop(Attempt::start(&source));
        assert_eq!(source.selection(), 5);
        // Its requests moved past a run of endpoints that failed.
        let attempt = Attempt::start(&source);
        source.select(9);
        drop(attempt);
        assert_eq!(source.selection(), 9);
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _attempt = Attempt::start(&source);
            panic!("the builder panicked on served data");
        }));
        assert!(panicked.is_err());
        assert_eq!(source.selection(), 10);
    }

    #[test]
    fn cadence_jitter_is_deterministic_per_seed() {
        let interval = Duration::from_secs(60);
        let waits = |seed: u64| {
            let mut cadence = Cadence::new(interval, seed);
            let mut waits = vec![cadence.first()];
            waits.extend((0..8).map(|_| cadence.after_success()));
            waits
        };
        assert_eq!(waits(7), waits(7));
        assert_ne!(waits(7), waits(8));
        let spread: std::collections::BTreeSet<_> = waits(7).into_iter().skip(1).collect();
        assert!(spread.len() > 1, "jitter varies between polls");
        let mut zero = Cadence::new(Duration::ZERO, 1);
        assert_eq!(zero.first(), Duration::ZERO);
        assert_eq!(zero.after_failure(), Duration::ZERO);
    }

    #[test]
    fn lanes_of_one_node_get_distinct_seeds() {
        let seeds: std::collections::BTreeSet<_> = ROUTES
            .iter()
            .map(|network| lane_seed(5, *network))
            .collect();
        assert_eq!(seeds.len(), ROUTES.len());
        assert_eq!(
            lane_seed(5, SccpNetworkV1::TonMainnet),
            lane_seed(5, SccpNetworkV1::TonMainnet)
        );
        assert_ne!(
            lane_seed(5, SccpNetworkV1::TonMainnet),
            lane_seed(6, SccpNetworkV1::TonMainnet)
        );
    }

    #[test]
    fn a_disabled_light_client_duty_starts_no_task() {
        let config = SccpLightClientKeeper {
            enabled: false,
            ..SccpLightClientKeeper::default()
        };
        let host = Arc::new(FakeHost::default());
        assert!(start_advances(host, config, 0, ShutdownSignal::new()).is_none());
    }

    /// An empty node: committed state without SCCP and a local queue.
    pub(super) fn node() -> (Arc<State>, Arc<Queue>) {
        let state = Arc::new(State::new_for_testing(
            World::new(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        ));
        let (events, _) = tokio::sync::broadcast::channel(1);
        let queue = Arc::new(Queue::from_config(QueueConfig::default(), events));
        (state, queue)
    }

    /// The default `[sccp.keeper]` of a node whose Kura store is `dir`.
    fn keeper_config(dir: &Path) -> SccpKeeper {
        SccpKeeper::defaults_for_kura_store_dir(&WithOrigin::inline(dir.to_path_buf()))
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777
    }

    #[tokio::test]
    async fn the_keeper_generates_its_key_on_first_start_and_keeps_it() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let shutdown = ShutdownSignal::new();
        let peer = PeerId::new(KeyPair::random().public_key().clone());
        let config = keeper_config(dir.path());
        let key_dir = dir.path().join("sccp").join("keeper-key");
        assert_eq!(config.key_dir_path(), key_dir);
        let started = |config: &SccpKeeper, light_client: SccpLightClientKeeper| {
            let (state, queue) = node();
            start(state, queue, &peer, config, light_client, shutdown.clone()).is_some()
        };
        let idle = || SccpLightClientKeeper {
            enabled: false,
            ..SccpLightClientKeeper::default()
        };

        // A disabled keeper touches nothing.
        let mut disabled = config.clone();
        disabled.enabled = false;
        assert!(!started(&disabled, SccpLightClientKeeper::default()));
        assert!(!key_dir.exists());

        // The first start generates the key into the empty, owner-only directory; the node
        // holds no registered key of any kind.
        assert!(started(&config, SccpLightClientKeeper::default()));
        let key_file = key_dir.join(key_store::KEY_FILE_NAME);
        #[cfg(unix)]
        {
            assert_eq!(mode(&key_dir), 0o700);
            assert_eq!(mode(&key_file), 0o600);
        }
        #[cfg(windows)]
        iroha_fs::PrivateDirectory::open_exact(&key_dir)
            .expect("owner-only keeper directory")
            .open_retained_private(key_store::KEY_FILE_NAME)
            .expect("single-link owner-only keeper key");
        let key = std::fs::read(&key_file).expect("key file");

        // Later starts keep the key, also when only the key is needed.
        assert!(started(&config, SccpLightClientKeeper::default()));
        assert!(
            started(&config, idle()),
            "heartbeat duty runs independently"
        );
        let mut heartbeat_only = config.clone();
        heartbeat_only.watch = false;
        assert!(
            started(&heartbeat_only, idle()),
            "local heartbeat alone runs"
        );
        let mut no_duties = config.clone();
        no_duties.keepalive = false;
        assert!(started(&no_duties, idle()), "watch duty runs independently");
        no_duties.watch = false;
        assert!(!started(&no_duties, idle()), "no duty is enabled");
        assert_eq!(std::fs::read(&key_file).expect("key file"), key);

        // The key is generated even when the light-client duty is off.
        let other = tempfile::tempdir().expect("temporary directory");
        assert!(started(&keeper_config(other.path()), idle()));
        assert!(
            other
                .path()
                .join("sccp/keeper-key")
                .join(key_store::KEY_FILE_NAME)
                .is_file()
        );

        // An unusable key directory leaves the keeper inert; the node goes on.
        let mut unusable = config.clone();
        let not_a_directory = dir.path().join("file");
        std::fs::write(&not_a_directory, b"x").expect("write file");
        unusable.key_dir = WithOrigin::inline(not_a_directory);
        assert!(!started(&unusable, SccpLightClientKeeper::default()));
        #[cfg(unix)]
        {
            let mut linked = config;
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&key_dir, &link).expect("symlink");
            linked.key_dir = WithOrigin::inline(link);
            assert!(!started(&linked, SccpLightClientKeeper::default()));
        }
        #[cfg(windows)]
        {
            let alias = key_dir.join("alias");
            std::fs::hard_link(&key_file, &alias).expect("shared key fixture");
            assert!(!started(&heartbeat_only, idle()));
            std::fs::remove_file(alias).unwrap();
            assert!(started(&heartbeat_only, idle()));
            assert_eq!(std::fs::read(&key_file).unwrap(), key);
        }
        shutdown.send();
    }

    /// A decodable advance of `network` that proves nothing.
    fn empty_advance(network: SccpNetworkV1) -> AdvanceSccpLightClientV1 {
        use iroha_sccp::light_client::{
            bsc::BscLcAdvanceV1, ethereum::EthereumLcAdvanceV1, proof::SccpLcAdvanceV1,
        };
        let advance = if network == SccpNetworkV1::BscMainnet {
            SccpLcAdvanceV1::Bsc(BscLcAdvanceV1 { steps: Vec::new() })
        } else {
            SccpLcAdvanceV1::Ethereum(EthereumLcAdvanceV1 {
                updates: Vec::new(),
            })
        };
        AdvanceSccpLightClientV1 {
            network,
            expected_state_hash: None,
            advance: advance.to_bytes().expect("bounded advance"),
        }
    }

    #[tokio::test]
    async fn submissions_on_a_node_without_sccp_fail_without_panicking() {
        let (state, queue) = node();
        let key = KeyPair::random();
        let advance = empty_advance(SccpNetworkV1::BscMainnet);
        let error = submit_transaction(&state, &queue, &key, InstructionBox::from(advance))
            .expect_err("an uninitialized node cannot admit a keeper transaction");
        assert_eq!(
            format!("{error:#}"),
            "quote SCCP transaction: Rejected(ConfigInvalid(\"fee admission requires immutable root scope\"))",
            "an uninitialized root must fail fee admission before SCCP verification"
        );
        let host = NodeHost {
            state,
            queue,
            key,
            l5_cursors: parking_lot::Mutex::default(),
        };
        for (index, network) in ROUTES.into_iter().enumerate() {
            assert!(host.l5_cursors.lock().get(index).is_some());
            let local = host.local(network);
            assert!(local.light_client.is_none() && !local.aged);
        }
        assert!(
            host.submit(
                SccpChainProfilesV1::genesis(),
                empty_advance(SccpNetworkV1::EthereumMainnet)
            )
            .is_err()
        );
    }

    /// With SCCP in committed state, an advance signed by a fresh keeper key (no account, no
    /// funds) is quoted fee-exempt and passes the queue's authority gate: what refuses it is
    /// SCCP pre-verification of the advance itself.
    #[tokio::test]
    async fn the_unregistered_keeper_key_reaches_sccp_pre_verification() {
        use std::num::NonZeroU64;

        use iroha_data_model::{
            block::{
                BlockHeader,
                consensus::{SumeragiGenesisContextParameters, SumeragiRootScope},
            },
            parameter::{
                Parameter,
                custom::CustomParameter,
                system::{
                    ConsensusFingerprint, ConsensusHandshakeMetadata, SumeragiConsensusMode,
                    consensus_metadata,
                },
            },
            sccp::params::SccpParametersV1,
        };

        // Fee quoting needs the explicit immutable root scope of the network.
        let mut context = SumeragiGenesisContextParameters::recommended();
        context.root_scope = SumeragiRootScope::Global;
        let metadata = ConsensusHandshakeMetadata {
            mode: SumeragiConsensusMode::Permissioned,
            block_cadence_ms: NonZeroU64::new(1_000).expect("nonzero"),
            wire_protocol_version: u32::from(iroha_data_model::sumeragi::PROTOCOL_VERSION),
            consensus_fingerprint: ConsensusFingerprint::new([0x5c; 32]),
            sumeragi_context: context,
        };
        metadata.validate().expect("valid metadata");
        let world = World::new();
        {
            let mut block = world.block();
            block
                .set_parameter_for_testing(Parameter::Custom(CustomParameter::new(
                    consensus_metadata::handshake_meta_id(),
                    iroha_primitives::json::Json::new(metadata),
                )))
                .expect("install the signed SCCP handshake fixture");
            // Leave the crypto policy absent for the first admission probe; the
            // subsequent probes install explicit disallowed and allowed policies.
            block
                .set_parameter_for_testing(Parameter::Custom(
                    iroha_config::parameters::defaults::nexus::fees::genesis_policy()
                        .into_custom_parameter()
                        .expect("canonical root fee fixture"),
                ))
                .expect("install committed root fees before quoting");
            block.commit();
        }
        let state = Arc::new(State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        ));
        let (_, queue) = node();
        {
            let header = BlockHeader::new(NonZeroU64::new(1).expect("nonzero"), None, None, 0, 0);
            let mut block = state.block(header);
            let mut transaction = block.transaction();
            store::parameters::set(&mut transaction, Some(SccpParametersV1::taira_default()));
            transaction.apply();
            block
                .commit_world_overlay_for_testing()
                .expect("commit SCCP parameters");
        }
        let key = KeyPair::from_seed(vec![0x5c; 32], iroha_crypto::Algorithm::Ed25519);
        let authority = AccountId::new(key.public_key().clone());
        assert!(
            state.view().world().account(&authority).is_err(),
            "the keeper key has no account"
        );
        assert!(
            state
                .transaction_admission_parameters()
                .crypto_policy()
                .is_none(),
            "the initial probe requires a missing committed crypto policy"
        );
        let error = submit_transaction_at(
            &state,
            &queue,
            &key,
            InstructionBox::from(empty_advance(SccpNetworkV1::EthereumMainnet)),
            wall_clock_ms(),
        )
        .expect_err("ordinary admission requires a committed crypto policy");
        assert_eq!(
            error
                .downcast_ref::<iroha_core::execution_attempt::ExecutionDeferred>()
                .expect("missing policy is an unfinished attempt")
                .reason(),
            ivm::error::ExecutionDeferral::CryptoAdmissionPolicyUnavailable,
        );
        for algorithm in [
            iroha_crypto::Algorithm::Secp256k1,
            iroha_crypto::Algorithm::Ed25519,
        ] {
            let header = BlockHeader::new(NonZeroU64::new(1).expect("nonzero"), None, None, 0, 0);
            let mut block = state.block(header);
            block
                .world
                .set_parameter_for_testing(
                    iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                        algorithm,
                    ])
                    .expect("explicit fixture policy")
                    .into_parameter()
                    .expect("canonical fixture policy"),
                )
                .expect("install the committed policy");
            block
                .commit_world_overlay_for_testing()
                .expect("publish the committed policy");
            if algorithm == iroha_crypto::Algorithm::Secp256k1 {
                let error = submit_transaction_at(
                    &state,
                    &queue,
                    &key,
                    InstructionBox::from(empty_advance(SccpNetworkV1::EthereumMainnet)),
                    wall_clock_ms(),
                )
                .expect_err("the keeper's Ed25519 key is not permitted");
                assert!(matches!(
                    error.downcast_ref::<iroha_core::tx::AcceptTransactionFail>(),
                    Some(iroha_core::tx::AcceptTransactionFail::SignatureVerification(failure))
                        if failure.code() == iroha_core::tx::SignatureRejectionCode::AlgorithmNotPermitted
                ));
            }
        }
        // A cancelled poll must stop even after the key and transaction
        // have passed ordinary admission, before queue pre-verification.
        let advance = empty_advance(SccpNetworkV1::EthereumMainnet);
        let error = submit_transaction_if(
            &state,
            &queue,
            &key,
            InstructionBox::from(advance.clone()),
            wall_clock_ms(),
            || eyre::bail!("watch stopped"),
        )
        .expect_err("the watch was cancelled before enqueue");
        assert_eq!(error.to_string(), "watch stopped");
        assert_eq!(queue.queued_len(), 0);
        let error = submit_transaction(&state, &queue, &key, InstructionBox::from(advance))
            .expect_err("no light client is installed");
        let reason = format!("{error:#}");
        assert!(
            reason.contains("the light client is not installed"),
            "{reason}"
        );
        // A `Backfill` is not exempt, so the same key is refused before SCCP looks at it.
        let backfill = AdvanceSccpLightClientV1 {
            network: SccpNetworkV1::EthereumMainnet,
            expected_state_hash: None,
            advance: iroha_sccp::light_client::proof::SccpLcAdvanceV1::Backfill {
                segment: iroha_sccp::light_client::proof::SccpLcSegmentV1::Ethereum(
                    iroha_sccp::light_client::ethereum::EthereumHeaderSegmentV1 {
                        headers: Vec::new(),
                    },
                ),
            }
            .to_bytes()
            .expect("bounded advance"),
        };
        let error = submit_transaction(&state, &queue, &key, InstructionBox::from(backfill))
            .expect_err("a Backfill owes the ordinary fee");
        let reason = format!("{error:#}");
        assert!(
            !reason.contains("the light client is not installed"),
            "{reason}"
        );
    }

    #[test]
    fn every_route_of_a_chain_can_make_its_light_client_lag() {
        for lagging in ROUTES {
            for chain in CHAINS {
                let mut scanned = Vec::new();
                let any = any_route_lagging(&mut Default::default(), chain, |route, _| {
                    scanned.push(route);
                    route == lagging
                });
                assert_eq!(
                    any,
                    lagging.source_chain() == chain,
                    "{lagging:?} {chain:?}"
                );
                let routes: Vec<_> = ROUTES
                    .into_iter()
                    .filter(|route| route.source_chain() == chain)
                    .collect();
                assert_eq!(
                    scanned, routes,
                    "each route of the chain moves its scan once"
                );
            }
        }
    }

    /// Every chain of the default configuration has one lane, in [`CHAINS`] order, however many
    /// routes it carries.
    fn assert_default_lanes(lanes: &[Lane]) {
        let networks: Vec<_> = lanes.iter().map(Lane::network).collect();
        assert_eq!(networks, CHAINS);
    }

    #[tokio::test]
    async fn the_default_keeper_builds_inside_a_current_thread_runtime() {
        let lanes = build(Arc::new(SccpLightClientKeeper::default()), 1).await;
        assert_default_lanes(&lanes);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_default_keeper_builds_inside_a_multi_thread_runtime() {
        let lanes = build(Arc::new(SccpLightClientKeeper::default()), 1).await;
        assert_default_lanes(&lanes);
        // The lanes, like the keeper task that owns them, are dropped on an async worker.
        drop(lanes);
    }

    #[tokio::test]
    async fn an_enabled_keeper_runs_until_shutdown() {
        let shutdown = ShutdownSignal::new();
        let host = Arc::new(FakeHost::default());
        let config = fast_config(3_600_000, 1_000);
        let task = tokio::spawn(run(Vec::new(), host, Arc::new(config), shutdown.clone()));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !task.is_finished(),
            "a keeper without lanes waits for shutdown"
        );
        shutdown.send();
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("the keeper stops on shutdown")
            .expect("the keeper does not panic");
    }

    /// Waits (asynchronously, so a current-thread runtime keeps running) until `ready`.
    async fn eventually(what: &str, ready: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !ready() {
            assert!(Instant::now() < deadline, "timed out waiting until {what}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn networks_are_scheduled_independently_with_backoff() {
        let shutdown = ShutdownSignal::new();
        let host = Arc::new(FakeHost::default());
        host.set_aged(SccpNetworkV1::TonMainnet, true);
        let config = Arc::new(fast_config(25, 1_000));
        let working = Arc::new(ScriptedSource::new(false));
        let failing = Arc::new(ScriptedSource::new(true));
        let aged = Arc::new(ScriptedSource::new(false));
        let lane = |network, source: Arc<dyn AdvanceSource>| {
            Lane::new(
                network,
                source,
                PollBudget::new(),
                Cadence::new(config.poll_interval, lane_seed(9, network)),
            )
        };
        let lanes = vec![
            lane(SccpNetworkV1::BscMainnet, shared(&working)),
            lane(SccpNetworkV1::EthereumMainnet, shared(&failing)),
            lane(SccpNetworkV1::TonMainnet, shared(&aged)),
        ];
        let keeper = tokio::spawn(run(
            lanes,
            Arc::clone(&host),
            Arc::clone(&config),
            shutdown.clone(),
        ));
        eventually("the working network was advanced ten times", || {
            host.submissions(SccpNetworkV1::BscMainnet) >= 10
        })
        .await;
        // The aged TON light client is read but no RPC is spent on it.
        assert!(host.reads(SccpNetworkV1::TonMainnet) >= 2);
        assert!(aged.calls().is_empty());
        assert_eq!(host.submissions(SccpNetworkV1::TonMainnet), 0);
        // The failing Ethereum network backs off: its waits grow while BSC keeps its cadence.
        let ethereum = failing.calls();
        let bsc = working.calls();
        assert!(
            ethereum.len() < bsc.len(),
            "Ethereum {} vs BSC {}",
            ethereum.len(),
            bsc.len()
        );
        assert_eq!(host.submissions(SccpNetworkV1::EthereumMainnet), 0);
        eventually("Ethereum failed three times", || failing.calls().len() >= 3).await;
        assert!(
            failing.selection() >= 2,
            "each failed Ethereum build moved to other endpoints"
        );
        assert_eq!(working.selection(), 0);
        let ethereum = failing.calls();
        let first_gap = ethereum[1].duration_since(ethereum[0]);
        let second_gap = ethereum[2].duration_since(ethereum[1]);
        assert!(
            first_gap >= config.poll_interval * 2,
            "the first retry waits twice the interval: {first_gap:?}"
        );
        assert!(
            second_gap >= config.poll_interval * 4,
            "the second retry waits four times the interval: {second_gap:?}"
        );
        // Re-initialization makes the aged light client advanceable again.
        host.set_aged(SccpNetworkV1::TonMainnet, false);
        eventually("TON was advanced after recovery", || {
            host.submissions(SccpNetworkV1::TonMainnet) >= 1
        })
        .await;
        shutdown.send();
        tokio::time::timeout(Duration::from_secs(5), keeper)
            .await
            .expect("the keeper stops on shutdown")
            .expect("the keeper does not panic");
    }

    /// The async side of the keeper runs on the only thread of a current-thread runtime while a
    /// hung endpoint blocks a build on a blocking worker.
    #[tokio::test(flavor = "current_thread")]
    async fn a_hung_endpoint_blocks_neither_the_runtime_nor_the_other_networks() {
        let shutdown = ShutdownSignal::new();
        let host = Arc::new(FakeHost::default());
        let config = Arc::new(fast_config(10, 50));
        let hung = Arc::new(GatedSource::default());
        let working = Arc::new(ScriptedSource::new(false));
        let lane = |network, source: Arc<dyn AdvanceSource>| {
            Lane::new(
                network,
                source,
                PollBudget::new(),
                Cadence::new(config.poll_interval, lane_seed(1, network)),
            )
        };
        let keeper = tokio::spawn(run(
            vec![
                lane(SccpNetworkV1::EthereumMainnet, shared(&hung)),
                lane(SccpNetworkV1::TonMainnet, shared(&working)),
            ],
            Arc::clone(&host),
            Arc::clone(&config),
            shutdown.clone(),
        ));
        eventually("the build hung", || hung.entered() == 1).await;
        let before = host.submissions(SccpNetworkV1::TonMainnet);
        eventually("the other network kept its cadence", || {
            host.submissions(SccpNetworkV1::TonMainnet) >= before + 5
        })
        .await;
        assert_eq!(hung.entered(), 1, "the hung build is still the only one");
        assert_eq!(host.submissions(SccpNetworkV1::EthereumMainnet), 0);
        hung.open();
        eventually("the keeper submitted after the endpoint answered", || {
            host.submissions(SccpNetworkV1::EthereumMainnet) >= 1
        })
        .await;
        shutdown.send();
        tokio::time::timeout(Duration::from_secs(10), keeper)
            .await
            .expect("the keeper stops on shutdown")
            .expect("the keeper does not panic");
    }

    #[tokio::test]
    async fn a_refused_submission_fails_the_poll() {
        let host = Arc::new(FakeHost::default());
        let config = Arc::new(fast_config(25, 1_000));
        let source = Arc::new(ScriptedSource::new(false));
        let mut lane = Lane::new(
            SccpNetworkV1::BscMainnet,
            shared(&source),
            PollBudget::new(),
            Cadence::new(config.poll_interval, 1),
        );
        host.set_refusing(true);
        assert_eq!(
            lane.poll(&host, &config).await,
            Poll::Failed,
            "a refused submission is a failed poll, which backs the lane off"
        );
        assert_eq!(host.submissions(SccpNetworkV1::BscMainnet), 0);
        assert_eq!(source.selection(), 0, "the endpoints are not to blame");
        host.set_refusing(false);
        assert_eq!(lane.poll(&host, &config).await, Poll::Done);
        assert_eq!(host.submissions(SccpNetworkV1::BscMainnet), 1);
        // An aged light client spends neither a build nor a submission.
        host.set_aged(SccpNetworkV1::BscMainnet, true);
        assert_eq!(lane.poll(&host, &config).await, Poll::Done);
        assert_eq!(source.calls().len(), 2);
        assert_eq!(host.submissions(SccpNetworkV1::BscMainnet), 1);
    }

    #[tokio::test]
    async fn completed_original_source_rejection_rotates_without_discrediting_local_refusal() {
        let host = Arc::new(FakeHost::default());
        let config = Arc::new(fast_config(25, 1_000));
        let source = Arc::new(ScriptedSource::new(false));
        let mut lane = Lane::new(
            SccpNetworkV1::BscMainnet,
            shared(&source),
            PollBudget::new(),
            Cadence::new(config.poll_interval, 1),
        );
        host.set_invalid_source(true);
        assert_eq!(lane.poll(&host, &config).await, Poll::Failed);
        assert_eq!(source.selection(), 1);
        assert_eq!(host.submissions(SccpNetworkV1::BscMainnet), 0);
        host.set_invalid_source(false);
        host.set_refusing(true);
        assert_eq!(lane.poll(&host, &config).await, Poll::Failed);
        assert_eq!(
            source.selection(),
            1,
            "local refusal must not discredit endpoints"
        );
        host.set_refusing(false);
        assert_eq!(lane.poll(&host, &config).await, Poll::Done);
        assert_eq!(source.selection(), 1);
        assert_eq!(host.submissions(SccpNetworkV1::BscMainnet), 1);
    }

    #[tokio::test]
    async fn every_build_uses_the_original_poll_profile_and_unavailable_profiles_spend_no_rpc() {
        let network = SccpNetworkV1::BscMainnet;
        let host = Arc::new(FakeHost::default());
        let source = Arc::new(ScriptedSource::new(false));
        let config = Arc::new(fast_config(10, 1_000));
        let mut lane = Lane::new(
            network,
            shared(&source),
            PollBudget::new(),
            Cadence::new(config.poll_interval, 8),
        );
        let first = *SccpChainProfilesV1::genesis();
        let mut second = first;
        second.bsc.supported_until_ms -= 1;
        host.set_profiles(Some(&first));
        assert_eq!(lane.poll(&host, &config).await, Poll::Done);
        host.set_profiles(None);
        assert_eq!(lane.poll(&host, &config).await, Poll::Failed);
        assert_eq!(
            source.calls().len(),
            1,
            "unresolved committed profile cannot use the initial transport profile"
        );
        assert_eq!(host.submissions(network), 1);
        host.set_profiles(Some(&second));
        assert_eq!(lane.poll(&host, &config).await, Poll::Done);
        assert_eq!(
            source.profiles(),
            vec![first, second],
            "an activation is observed without rebuilding endpoint clients"
        );
    }

    #[tokio::test]
    async fn every_failed_build_moves_the_lane_to_its_next_sources() {
        fn inconsistent() -> BuildError {
            BuildError::Inconsistent("a header does not hash to its hash".to_owned())
        }
        fn malformed() -> BuildError {
            BuildError::Json("an update is not an object".to_owned())
        }
        fn frozen() -> BuildError {
            BuildError::NotServed("a finalized block above the light client's 7".to_owned())
        }
        fn exhausted() -> BuildError {
            BuildError::Rpc(iroha_sccp_rpc::RpcError::Exhausted {
                failures: Vec::new(),
            })
        }
        let host = Arc::new(FakeHost::default());
        let config = Arc::new(fast_config(25, 1_000));
        let lane = |source: Arc<dyn AdvanceSource>| {
            Lane::new(
                SccpNetworkV1::BscMainnet,
                source,
                PollBudget::new(),
                Cadence::new(config.poll_interval, 1),
            )
        };
        // A spent budget moves it as well: an endpoint that answers each request just in time
        // would otherwise hold the lane for good.
        let cases: [fn() -> BuildError; 4] = [inconsistent, malformed, frozen, exhausted];
        for error in cases {
            let source = Arc::new(ScriptedSource::failing_with(error));
            let mut failing = lane(shared(&source));
            for polls in 1..=3 {
                assert_eq!(
                    failing.poll(&host, &config).await,
                    Poll::Failed,
                    "a failed build fails the poll"
                );
                assert_eq!(source.calls().len(), polls);
                assert_eq!(source.selection(), polls, "{}", error());
            }
        }
        assert_eq!(host.submissions(SccpNetworkV1::BscMainnet), 0);
        let working = Arc::new(ScriptedSource::new(false));
        let mut advancing = lane(shared(&working));
        assert_eq!(advancing.poll(&host, &config).await, Poll::Done);
        assert_eq!(working.selection(), 0);
        assert_eq!(host.submissions(SccpNetworkV1::BscMainnet), 1);
        assert_eq!(
            working.budgets(),
            vec![advance_budget(
                &config,
                &light_client(SccpNetworkV1::BscMainnet, 0)
            )],
            "the lane steps its advance to the light client's and the keeper's bounds"
        );
    }

    #[tokio::test]
    async fn waiting_for_a_ton_key_block_is_not_a_failure_until_a_round_has_passed() {
        fn up_to_date() -> BuildError {
            BuildError::UpToDate("no key block after the newest stored one".to_owned())
        }
        let ton = SccpNetworkV1::TonMainnet;
        let bsc = SccpNetworkV1::BscMainnet;
        let now = wall_clock_ms();
        for (network, head_ms, expected) in [
            (ton, now - TON_ROUND_MS / 2, Poll::Waiting),
            (ton, now - TON_ROUND_MS - 60_000, Poll::Failed),
            // The other chains finalize something new within minutes.
            (bsc, now - TON_ROUND_MS / 2, Poll::Failed),
        ] {
            let host = Arc::new(FakeHost::default());
            host.set_head_ms(head_ms);
            let config = Arc::new(fast_config(25, 1_000));
            let source = Arc::new(ScriptedSource::failing_with(up_to_date));
            let mut lane = Lane::new(
                network,
                shared(&source),
                PollBudget::new(),
                Cadence::new(config.poll_interval, 1),
            );
            assert_eq!(lane.poll(&host, &config).await, expected);
            assert_eq!(source.calls().len(), 1);
            assert_eq!(source.selection(), 1, "the next poll asks other endpoints");
            assert_eq!(host.submissions(network), 0);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_overrun_poll_fails_and_blocks_only_its_own_network() {
        let shutdown = ShutdownSignal::new();
        let host = Arc::new(FakeHost::default());
        let config = Arc::new(fast_config(20, 60));
        let hung = Arc::new(GatedSource::default());
        let working = Arc::new(ScriptedSource::new(false));
        let lane = |network, source: Arc<dyn AdvanceSource>| {
            Lane::new(
                network,
                source,
                PollBudget::new(),
                Cadence::new(config.poll_interval, lane_seed(3, network)),
            )
        };
        let keeper = tokio::spawn(run(
            vec![
                lane(SccpNetworkV1::EthereumMainnet, shared(&hung)),
                lane(SccpNetworkV1::BscMainnet, shared(&working)),
            ],
            Arc::clone(&host),
            Arc::clone(&config),
            shutdown.clone(),
        ));
        eventually("the build hung", || hung.entered() == 1).await;
        // Several overrun budgets later the hung build is still the only one.
        tokio::time::sleep(config.poll_budget * 5).await;
        // The hung Ethereum build never delays the other networks.
        eventually("the working network was advanced ten times", || {
            host.submissions(SccpNetworkV1::BscMainnet) >= 10
        })
        .await;
        assert_eq!(
            hung.entered(),
            1,
            "one hung build, no second poll beside it"
        );
        assert_eq!(host.submissions(SccpNetworkV1::EthereumMainnet), 0);
        // Once the endpoint answers, a later poll builds and submits again.
        hung.open();
        eventually("a later poll submitted", || {
            host.submissions(SccpNetworkV1::EthereumMainnet) >= 1
        })
        .await;
        assert_eq!(
            hung.selection(),
            1,
            "a build that succeeds too late leaves its sources as well"
        );
        assert!(hung.entered() >= 2);
        shutdown.send();
        tokio::time::timeout(Duration::from_secs(5), keeper)
            .await
            .expect("the keeper stops on shutdown")
            .expect("the keeper does not panic");
    }
}
