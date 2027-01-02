//! Supervised historical share exchange. Only the local verified cursor can
//! advance signing. Neither network admission nor a Torii read can mint a share.
use super::{
    Ingress, Sender, ValidatorV1, issuer_path,
    validator::collection::{Collector, Message},
};
use crate::{
    IrohaNetwork, NetworkMessage,
    state::{State, StateReadOnly},
    sumeragi::{finality::NativeFinalityCursorV1, node::NodeHandle},
};
use iroha_crypto::PublicKey;
use iroha_data_model::{
    block::consensus::SumeragiRootScope, sumeragi_finality::authenticated_genesis,
};
use iroha_futures::supervisor::{Child, OnShutdown, ShutdownSignal};
use iroha_model_base::peer::PeerId;
use std::{
    io,
    num::{NonZeroU16, NonZeroU64, NonZeroUsize},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

// A prover panic is a provider error. Never suppress consensus supervision.
// Restrict Rayon to one physical worker so nested parallel sections run inside
// the same thread-local panic boundary, independent of the global Rayon pool.
fn prove_isolated<T: Send>(operation: impl FnOnce() -> io::Result<T> + Send) -> io::Result<T> {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .thread_name(|_| "xmss-prover".into())
        .build()
        .map_err(io::Error::other)?;
    pool.install(|| iroha_panic_hook::catch_unwind_suppressed(operation))
        .map_err(|_| io::Error::other("XMSS provider stopped"))?
}

fn post(net: &IrohaNetwork, peer: &PeerId, bytes: Arc<Vec<u8>>) {
    net.post(iroha_p2p::Post {
        peer_id: peer.clone(),
        priority: iroha_p2p::Priority::Low,
        data: NetworkMessage::Xmss(bytes),
    });
}

struct Worker {
    root: PathBuf,
    peers: Vec<PeerId>,
    cursor: NativeFinalityCursorV1,
    collector: Collector,
    retry: Instant,
    retry_offset: usize,
}

impl Worker {
    fn open(
        state: &State,
        identity: &PublicKey,
        explicit: Option<&std::path::Path>,
    ) -> io::Result<Option<Self>> {
        let root = state.kura().store_root();
        let auth = {
            let view = state
                .try_view_once()
                .map_err(|_| io::ErrorKind::WouldBlock)?;
            let block = view
                .kura()
                .get_block(NonZeroUsize::MIN, &view.execution_budget())
                .map_err(|_| io::ErrorKind::WouldBlock)?
                .ok_or(io::ErrorKind::WouldBlock)?;
            let original = block
                .canonical_resultless_proposal()
                .map_err(|_| invalid())?;
            let auth = authenticated_genesis(&original).map_err(|_| invalid())?;
            if auth.network_id() != *state.network_id_ref() {
                return Err(invalid());
            }
            auth
        };
        let Some(roster) = auth.xmss_roster().cloned() else {
            return Ok(None);
        };
        let (epoch, scope) = auth.into_parts();
        if scope != SumeragiRootScope::Global {
            return Err(invalid());
        }
        let peers: Vec<_> = epoch
            .committee
            .iter()
            .map(|m| m.validator.clone())
            .collect();
        let Some(seat) = peers.iter().position(|peer| peer.public_key() == identity) else {
            return Ok(None);
        };
        let credential = roster
            .for_epoch(&epoch)
            .and_then(|keys| keys.get(seat))
            .ok_or_else(invalid)?;
        let signer =
            ValidatorV1::open_checked(&issuer_path(&root, explicit)?, identity, Some(credential))?;
        let collector = Collector::new(
            &root,
            roster,
            &epoch,
            state.chain_id_ref().to_string(),
            signer,
        )?;
        Ok(Some(Self {
            root,
            peers,
            collector,
            cursor: NativeFinalityCursorV1::new(scope),
            retry: Instant::now(),
            retry_offset: 0,
        }))
    }

    fn receive(&mut self, net: &IrohaNetwork, incoming: Ingress) {
        let (peer, bytes, _credit) = incoming;
        let Some(seat) = self.peers.iter().position(|id| id == &peer) else {
            return;
        };
        if seat == self.collector.seat {
            return;
        }
        match Message::decode(&bytes) {
            Ok(Message::Share(share)) => {
                self.collector.accept(seat, share);
            }
            Ok(Message::Request(network, height)) => {
                if let Ok(Some(share)) = self.collector.published(network, height)
                    && let Ok(packet) = Message::Share(share).encode()
                {
                    post(net, &peer, Arc::new(packet));
                }
            }
            Err(_) => {}
        }
    }

    fn tick(
        &mut self,
        state: &State,
        net: &IrohaNetwork,
        rx: &mut mpsc::Receiver<Ingress>,
        ready: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        for _ in 0..64 {
            let Ok(incoming) = rx.try_recv() else { break };
            self.receive(net, incoming);
        }
        if self.retry <= Instant::now() {
            self.retry = Instant::now() + Duration::from_secs(1);
            // Do not let a permanently silent first peer starve later requests.
            let count = self.collector.missing().count();
            if self.retry_offset >= count {
                self.retry_offset = 0;
            }
            for (seat, height) in self.collector.missing().skip(self.retry_offset).take(64) {
                let packet = Message::Request(self.collector.network, height).encode()?;
                post(net, &self.peers[seat], Arc::new(packet));
            }
            self.retry_offset += 64;
        }
        if !ready() {
            return Ok(());
        }
        if self.collector.pending_proof() {
            prove_isolated(|| self.collector.flush(&self.root, Some(state.kura())))?;
        }
        let Some(height) = self.collector.wanted() else {
            return Ok(());
        };
        if (state.committed_height() as u64) < height {
            return Ok(());
        }
        let receipt = {
            let Ok(view) = state.try_view_once() else {
                return Ok(());
            };
            self.cursor
                .advance_to_height(
                    &view,
                    NonZeroU64::new(height).ok_or_else(invalid)?,
                    &view.execution_budget(),
                    Instant::now() + Duration::from_secs(5),
                    NonZeroU16::new(64).expect("nonzero"),
                )
                .map_err(|_| io::ErrorKind::WouldBlock)?
        };
        let Some(receipt) = receipt else {
            return Ok(());
        };
        if !ready() {
            return Ok(());
        }
        let share = self
            .collector
            .advance(receipt.block(), Some(state.kura()))?;
        drop(receipt);
        let bytes = Arc::new(Message::Share(share).encode()?);
        for (seat, peer) in self.peers.iter().enumerate() {
            if seat != self.collector.seat {
                post(net, peer, Arc::clone(&bytes));
            }
        }
        Ok(())
    }
}

/// Start an independent bounded worker only after native recovery. The service
/// never participates in fork choice, transaction acceptance or block progress.
pub fn start(
    state: Arc<State>,
    node: NodeHandle,
    identity: PublicKey,
    issuer_dir: Option<PathBuf>,
    network: IrohaNetwork,
    shutdown: ShutdownSignal,
) -> (Sender, Child) {
    let (tx, mut rx) = mpsc::channel(256);
    let child = Child::new(
        tokio::spawn(async move {
            let mut recovery = node.startup_recovery();
            if !recovery.wait_for_success(&shutdown).await {
                return;
            }
            let mut active: Option<Worker> = None;
            let mut disabled = false;
            loop {
                tokio::select! {
                    biased;
                    () = recovery.failed() => break,
                    () = shutdown.receive() => break,
                    () = tokio::time::sleep(Duration::from_millis(100)), if !disabled => {}
                }
                let ready =
                    || recovery.is_ready() && !shutdown.is_sent() && node.halted().is_none();
                if !ready() {
                    break;
                }
                if state.committed_height() == 0 {
                    continue;
                }
                let result = tokio::task::block_in_place(|| {
                    iroha_panic_hook::catch_unwind_suppressed(|| -> io::Result<()> {
                        if active.is_none() {
                            active = Worker::open(&state, &identity, issuer_dir.as_deref())?;
                        }
                        if let Some(worker) = &mut active {
                            worker.tick(&state, &network, &mut rx, &ready)?;
                        } else {
                            disabled = true;
                        }
                        Ok(())
                    })
                    .map_err(|_| io::Error::other("XMSS service stopped"))?
                });
                if let Err(err) = result {
                    if err.kind() == io::ErrorKind::WouldBlock {
                        continue;
                    }
                    // No automatic reset, rollback, recovery signing or substitute signer.
                    iroha_logger::error!(kind=?err.kind(), "XMSS proof production stopped, inspect validator custody");
                    disabled = true;
                }
                if disabled {
                    rx.close();
                    while rx.try_recv().is_ok() {}
                }
            }
        }),
        OnShutdown::Wait(Duration::from_secs(30)),
    );
    (tx, child)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proof_panic_does_not_reach_validator_shutdown() {
        assert!(!iroha_panic_hook::is_suppressed());
        let result = prove_isolated(|| -> io::Result<()> {
            assert!(iroha_panic_hook::is_suppressed());
            assert_eq!(rayon::current_num_threads(), 1);
            panic!("injected prover failure");
        });
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Other);
        assert!(!iroha_panic_hook::is_suppressed());
        assert!(prove_isolated(|| Ok(iroha_panic_hook::is_suppressed())).unwrap());
    }
}
