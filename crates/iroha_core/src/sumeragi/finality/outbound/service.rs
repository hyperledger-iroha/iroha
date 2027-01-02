//! The supervised worker of the share round. It reads final blocks, signs and exchanges packets;
//! it takes no part in votes, blocks or transactions, and none of its failures stops the node.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use iroha_data_model::parameter::sccp_outbound_seats;
use iroha_futures::supervisor::{Child, OnShutdown, ShutdownSignal};
use iroha_model_base::peer::PeerId;
use iroha_p2p::peer::message::PeerMessageRetentionGuard;

use super::{
    OutboundErrorV1, OutboundStoreV1, Result,
    inbox::Inbox,
    round::{Received, Round},
    seat::Seat,
    wire::MessageV1,
};
use crate::{
    IrohaNetwork, NetworkMessage,
    smartcontracts::isi::sccp::outbound_seats::OutboundSeats,
    state::{State, WorldReadOnly},
    sumeragi::node::NodeHandle,
};

/// Longest packet of the share round.
pub const MAX_PACKET_BYTES: usize = crate::SCCP_SHARE_MAX_PACKET;

const TICK: Duration = Duration::from_millis(75);
/// Batches of final blocks that one tick reads while it catches up.
const TICK_BATCHES: usize = 4;
/// A peer whose share or aggregate was wrong is not read for this long.
const MUTE: Duration = Duration::from_secs(60);
/// Pause after a failed tick, and between two reports of failures.
const RETRY: Duration = Duration::from_secs(1);
const REPORT: Duration = Duration::from_secs(60);

/// A packet and its transport credit.
pub type Packet = (Arc<Vec<u8>>, PeerMessageRetentionGuard);
/// Nonblocking ingress of the worker.
pub type Sender = Arc<Inbox<Packet>>;

struct Worker {
    round: Round,
    /// `None` on a node without a seat.
    seat: Option<Seat>,
    muted: BTreeMap<PeerId, Instant>,
    /// The registered peers at the height `registered_at`.
    registered: BTreeSet<PeerId>,
    registered_at: usize,
}

/// What the metrics say about this node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Health {
    /// Signed genesis binds a key to this node.
    seated: bool,
    signs: bool,
    /// Final blocks without a certificate that a reader could get.
    waiting: usize,
}

impl Health {
    const fn signer_missing(self) -> bool {
        self.seated && !self.signs
    }

    fn publish(self) {
        if let Some(metrics) = iroha_telemetry::metrics::global() {
            metrics
                .sccp_outbound_signer_missing
                .set(i64::from(self.signer_missing()));
            metrics
                .sccp_outbound_waiting_blocks
                .set(i64::try_from(self.waiting).unwrap_or(i64::MAX));
        }
    }
}

/// How one step of the task ended.
#[derive(Debug)]
enum Step {
    Worked,
    /// Signed genesis binds no outbound keys: there is nothing to do on this network.
    Nothing,
    Failed(OutboundErrorV1),
    Panicked,
}

/// The worker with everything that opens it again.
struct Task<'t> {
    state: &'t State,
    identity: &'t PeerId,
    folder: &'t Path,
    worker: Option<Worker>,
    health: Health,
}

impl Task<'_> {
    /// Open the worker if need be and let it `work`. The health is right after every end.
    fn step(&mut self, work: impl FnOnce(&mut Worker) -> Result<()>) -> Step {
        let result = iroha_panic_hook::catch_unwind_suppressed(|| {
            if self.worker.is_none() {
                self.worker =
                    Worker::open(self.state, self.identity, self.folder, &mut self.health)?;
            }
            self.worker.as_mut().map(work).transpose()
        });
        let committed = self.state.committed_height();
        match (&result, &self.worker) {
            (Ok(Ok(None)), _) => self.health = Health::default(),
            (Ok(_), Some(worker)) => {
                self.health.signs = worker.round.signs();
                self.health.waiting = worker.round.missing(committed);
            }
            // Without a worker no reader gets a certificate of any block after genesis.
            _ => {
                self.health.signs = false;
                self.health.waiting = committed.saturating_sub(1);
            }
        }
        match result {
            Ok(Ok(Some(()))) => Step::Worked,
            Ok(Ok(None)) => Step::Nothing,
            Ok(Err(error)) => Step::Failed(error),
            Err(_) => Step::Panicked,
        }
    }
}

impl Worker {
    /// `None` on a network whose signed genesis binds no outbound keys.
    fn open(
        state: &State,
        identity: &PeerId,
        folder: &Path,
        health: &mut Health,
    ) -> Result<Option<Self>> {
        let seat = {
            let view = state
                .try_view_once()
                .map_err(|_| OutboundErrorV1::Source("State is busy"))?;
            let world = view.world();
            if !world
                .parameters()
                .custom()
                .contains_key(sccp_outbound_seats::parameter_id())
            {
                return Ok(None);
            }
            OutboundSeats::read(world)
                .map_err(|_| OutboundErrorV1::Source("the seats are unreadable"))?
                .key(identity)
                .copied()
        };
        health.seated = seat.is_some();
        let network = *state.network_id_ref();
        let store = Arc::new(OutboundStoreV1::open(folder, network)?);
        let now = Instant::now();
        let seat = seat.map(|key| {
            let validator = identity.public_key().clone();
            Seat::new(folder.to_path_buf(), network, validator, key, now)
        });
        // The first tick opens the signer.
        let round = Round::new(Arc::clone(&store), None, now)?;
        // Readers see the store only when this worker keeps it up to date.
        state.kura().attach_outbound_certificates(store);
        Ok(Some(Self {
            round,
            seat,
            muted: BTreeMap::new(),
            registered: BTreeSet::new(),
            registered_at: 0,
        }))
    }

    /// Read the waiting packets and give the answers to them.
    fn receive(
        &mut self,
        state: &State,
        inbox: &Inbox<Packet>,
        now: Instant,
    ) -> Result<Vec<(PeerId, MessageV1)>> {
        let committed = state.committed_height();
        // While State is busy the peers of the block before are good enough.
        if self.registered_at != committed
            && let Ok(view) = state.try_view_once()
        {
            self.registered = view.world().peers().iter().cloned().collect();
            self.registered_at = committed;
        }
        let packets = inbox.take(&self.registered);
        self.read(packets, now)
    }

    fn read<C>(
        &mut self,
        packets: Vec<(PeerId, bool, (Arc<Vec<u8>>, C))>,
        now: Instant,
    ) -> Result<Vec<(PeerId, MessageV1)>> {
        self.muted.retain(|_, until| *until > now);
        let mut asked = BTreeSet::new();
        let mut answers = Vec::new();
        for (peer, registered, (bytes, _credit)) in packets {
            if self.muted.contains_key(&peer) {
                continue;
            }
            let Some(message) = MessageV1::decode(&bytes) else {
                continue;
            };
            // A node that only follows the chain may ask; only a registered peer may answer.
            // One request needs up to 64 reads, so each node has one in a tick.
            let wanted = if matches!(message, MessageV1::Want { .. }) {
                asked.insert(peer.clone())
            } else {
                registered
            };
            if !wanted {
                continue;
            }
            match self.round.receive(message)? {
                Received::Answer(messages) => {
                    answers.extend(messages.into_iter().map(|message| (peer.clone(), message)));
                }
                Received::Wrong => {
                    iroha_logger::warn!(%peer, "peer sent a wrong SCCP share or certificate");
                    self.muted.insert(peer, now + MUTE);
                }
            }
        }
        Ok(answers)
    }

    fn tick(
        &mut self,
        state: &State,
        net: &IrohaNetwork,
        inbox: &Inbox<Packet>,
        ready: &dyn Fn() -> bool,
    ) -> Result<()> {
        let now = Instant::now();
        for (peer, answer) in &self.receive(state, inbox, now)? {
            post(net, peer, answer);
        }
        for _ in 0..TICK_BATCHES {
            if !ready() || !self.round.may_load(state.committed_height(), now)? {
                break;
            }
            // Busy State is no failure: the next tick reads again.
            let Ok(view) = state.try_view_once() else {
                break;
            };
            if !self.round.load(&view, now, ready)? {
                break;
            }
        }
        if !ready() {
            return Ok(());
        }
        for share in &self.sign(now) {
            broadcast(net, share);
        }
        self.round.finish()?;
        if let Some(want) = self.round.ask(now) {
            broadcast(net, &want);
        }
        Ok(())
    }

    /// The new shares of this node's seat. A failure leaves the rest of the round at work.
    fn sign(&mut self, now: Instant) -> Vec<MessageV1> {
        let Some(seat) = &mut self.seat else {
            return Vec::new();
        };
        if !self.round.signs() {
            self.round.set_signer(seat.open(now));
        }
        match self.round.sign() {
            Ok(shares) => {
                if !shares.is_empty() {
                    seat.worked();
                }
                shares
            }
            // Signing goes on when older heights have their certificates.
            Err(OutboundErrorV1::Backlog) => Vec::new(),
            Err(error) => {
                self.round.set_signer(None);
                seat.failed(&error, now);
                Vec::new()
            }
        }
    }
}

fn post(net: &IrohaNetwork, peer: &PeerId, message: &MessageV1) {
    if let Some(bytes) = message.encode() {
        net.post(iroha_p2p::Post {
            peer_id: peer.clone(),
            priority: iroha_p2p::Priority::Low,
            data: NetworkMessage::SccpShare(Arc::new(bytes)),
        });
    }
}

fn broadcast(net: &IrohaNetwork, message: &MessageV1) {
    if let Some(bytes) = message.encode() {
        net.broadcast(iroha_p2p::Broadcast {
            priority: iroha_p2p::Priority::Low,
            data: NetworkMessage::SccpShare(Arc::new(bytes)),
        });
    }
}

/// Start the worker after native recovery. `folder` holds the seat's key and record and the
/// certificates of the network; a node without a seat keeps the certificates only.
pub fn start(
    state: Arc<State>,
    node: NodeHandle,
    identity: PeerId,
    folder: PathBuf,
    network: IrohaNetwork,
    shutdown: ShutdownSignal,
) -> (Sender, Child) {
    let sender = Sender::default();
    let inbox = Arc::clone(&sender);
    let task = async move {
        run(
            &state, &node, &identity, &folder, &network, &inbox, &shutdown,
        )
        .await;
        inbox.close();
        // A supervised task that ends early would stop the node.
        shutdown.receive().await;
    };
    (
        sender,
        Child::new(
            tokio::spawn(task),
            OnShutdown::Wait(Duration::from_secs(30)),
        ),
    )
}

async fn run(
    state: &State,
    node: &NodeHandle,
    identity: &PeerId,
    folder: &Path,
    network: &IrohaNetwork,
    inbox: &Inbox<Packet>,
    shutdown: &ShutdownSignal,
) {
    let mut recovery = node.startup_recovery();
    if !recovery.wait_for_success(shutdown).await {
        return;
    }
    let mut task = Task {
        state,
        identity,
        folder,
        worker: None,
        health: Health::default(),
    };
    let mut pause = TICK;
    let mut reported: Option<Instant> = None;
    loop {
        tokio::select! {
            biased;
            () = recovery.failed() => break,
            () = shutdown.receive() => break,
            () = tokio::time::sleep(pause) => {}
        }
        let ready = || recovery.is_ready() && !shutdown.is_sent() && node.halted().is_none();
        if !ready() {
            break;
        }
        // The genesis that binds the keys may still be on its way.
        if state.committed_height() == 0 {
            continue;
        }
        let step = tokio::task::block_in_place(|| {
            task.step(|worker| worker.tick(state, network, inbox, &ready))
        });
        task.health.publish();
        pause = TICK;
        match step {
            Step::Worked => {}
            Step::Nothing => break,
            Step::Panicked => {
                iroha_logger::error!("the SCCP certificate worker panicked and stays off");
                break;
            }
            Step::Failed(error) => {
                pause = RETRY;
                if reported.is_none_or(|at| at.elapsed() >= REPORT) {
                    reported = Some(Instant::now());
                    iroha_logger::warn!(%error, "SCCP certificates of final blocks wait");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
