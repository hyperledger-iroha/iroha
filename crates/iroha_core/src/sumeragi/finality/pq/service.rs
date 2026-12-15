//! Supervised publication of PQ execution certificates from a running validator.
//! Release State before transport callbacks and retain one outstanding delivery
//! on failure. Only public vote frames enter through the transport boundary.

use super::{
    PqVoteCollectorV1,
    publisher::{PqFinalityPublisherV1, PqPublisherStepV1},
};
use crate::{
    snapshot::StartupRecovery,
    state::{State, StateReadOnly},
    sumeragi::node::NodeIdentity,
};
use iroha_data_model::NetworkId;
use iroha_futures::supervisor::{Child, OnShutdown, ShutdownSignal};
use std::{sync::Arc, time::Duration};

/// Deployment-owned private signer and public vote transport.
///
/// These operations run outside consensus. Bound local I/O time, queue sizes
/// and response lengths. Never take a signing key, initial roster or transition
/// plan from the public vote transport.
pub trait PqFinalityRuntimeV1: Send + Sync {
    /// Reopen the previously commissioned signer and independently pinned prefix.
    ///
    /// # Errors
    /// Refuse a missing signing record or any custody or provisioning mismatch.
    fn open(
        &self,
        network: NetworkId,
        identity: &NodeIdentity,
    ) -> std::io::Result<PqFinalityPublisherV1>;

    /// Return up to 31 untrusted public votes for the requested successor.
    /// Rotate sources so malformed votes cannot indefinitely exclude honest
    /// ones. A temporary read failure can return an empty batch.
    fn votes(&self, network: NetworkId, height: u64) -> Vec<Vec<u8>>;

    /// Idempotently publish the public artifacts. Return true only once every
    /// vote and certified decision has been durably accepted. A false return
    /// retries the same delivery before any further signing. Retain archived
    /// quorum frames to permit recovery from genesis.
    fn publish(&self, network: NetworkId, step: &PqPublisherStepV1) -> bool;
}

struct Worker {
    network: NetworkId,
    runtime: Arc<dyn PqFinalityRuntimeV1>,
    publisher: PqFinalityPublisherV1,
    pending: Option<PqPublisherStepV1>,
}

impl Worker {
    fn open(
        network: NetworkId,
        identity: &NodeIdentity,
        runtime: Arc<dyn PqFinalityRuntimeV1>,
    ) -> Option<Self> {
        let publisher = runtime.open(network, identity).ok()?;
        publisher.matches(network, identity).then_some(Self {
            network,
            runtime,
            publisher,
            pending: None,
        })
    }

    fn tick(&mut self, state: &State, ready: impl Fn() -> bool) -> Result<(), ()> {
        if !ready() {
            return Ok(());
        }
        if self.pending.is_none() {
            let height = self.publisher.next_height().ok_or(())?;
            {
                let Ok(view) = state.try_view_once() else {
                    return Ok(());
                };
                if *view.network_id() != self.network {
                    return Err(());
                }
                if view
                    .native_execution_tip()
                    .is_none_or(|tip| tip.height() < height)
                {
                    return Ok(());
                }
            }
            let frames = self.runtime.votes(self.network, height);
            let incoming = frames
                .iter()
                .take(31)
                .filter(|frame| (1..=PqVoteCollectorV1::MAX_FRAME_BYTES).contains(&frame.len()))
                .map(Vec::as_slice)
                .collect::<Vec<_>>();
            let Ok(view) = state.try_view_once() else {
                return Ok(());
            };
            if !ready() {
                return Ok(());
            }
            if *view.network_id() != self.network {
                return Err(());
            }
            let step = self.publisher.step(&view, &incoming).map_err(|_| ())?;
            if step.local_frame.is_some() || step.finalized.is_some() {
                self.pending = Some(step);
            }
        }
        if let Some(delivery) = &self.pending {
            if ready() && self.runtime.publish(self.network, delivery) {
                self.pending = None;
            }
        }
        Ok(())
    }
}

/// Attach to the validator supervisor. Never sign before authenticated recovery
/// or start a new step after revocation. A failed commissioned worker exits so
/// the supervisor can surface the failure. There is no classical substitute.
pub fn start(
    state: Arc<State>,
    identity: NodeIdentity,
    mut recovery: StartupRecovery,
    shutdown: ShutdownSignal,
    runtime: Arc<dyn PqFinalityRuntimeV1>,
) -> Child {
    Child::new(
        tokio::spawn(async move {
            if !recovery.wait_for_success(&shutdown).await {
                return;
            }
            let mut worker = None;
            let mut interval = tokio::time::interval(Duration::from_millis(250));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    biased;
                    () = recovery.failed() => break,
                    () = shutdown.receive() => break,
                    _ = interval.tick() => {}
                }
                let result = tokio::task::block_in_place(|| {
                    if worker.is_none() {
                        let Ok(view) = state.try_view_once() else {
                            return Ok(());
                        };
                        let network = *view.network_id();
                        drop(view);
                        worker = Worker::open(network, &identity, Arc::clone(&runtime));
                    }
                    worker
                        .as_mut()
                        .ok_or(())?
                        .tick(&state, || recovery.is_ready() && !shutdown.is_sent())
                });
                if result.is_err() {
                    iroha_logger::error!(
                        "Sumeragi PQ finality publisher refused local execution or signing state"
                    );
                    break;
                }
            }
        }),
        OnShutdown::Wait(Duration::from_secs(30)),
    )
}

#[cfg(test)]
mod tests {
    use super::super::{
        PqFinalitySignerV1,
        tests::{fixture, identity, initialized, roster},
    };
    use super::*;
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    struct Exchange {
        owner: Mutex<Option<PqFinalityPublisherV1>>,
        requests: AtomicUsize,
        deliveries: Mutex<Vec<Vec<u8>>>,
    }

    impl PqFinalityRuntimeV1 for Exchange {
        fn open(&self, _: NetworkId, _: &NodeIdentity) -> std::io::Result<PqFinalityPublisherV1> {
            self.owner
                .lock()
                .unwrap()
                .take()
                .ok_or_else(|| std::io::Error::other("already open"))
        }

        fn votes(&self, _: NetworkId, height: u64) -> Vec<Vec<u8>> {
            assert_eq!(height, 2);
            self.requests.fetch_add(1, Ordering::Relaxed);
            vec![vec![0; PqVoteCollectorV1::MAX_FRAME_BYTES + 1], vec![1; 4]]
        }

        fn publish(&self, _: NetworkId, step: &PqPublisherStepV1) -> bool {
            assert_eq!(step.height, 2);
            assert!(step.finalized.is_none());
            let mut sent = self.deliveries.lock().unwrap();
            sent.push(step.local_frame.as_ref().unwrap().clone());
            sent.len() > 1
        }
    }

    #[test]
    fn recovery_gates_signing_and_unacknowledged_bytes_survive_retry() {
        let dir = tempfile::tempdir().unwrap();
        let mut chain = fixture();
        let keys = roster();
        let peer = identity(&chain, 0);
        let genesis = initialized(&chain, &keys);
        let signer = PqFinalitySignerV1::create(
            &dir.path().join("pq"),
            chain.network_id(),
            &peer,
            keys[0].clone(),
        )
        .unwrap();
        let publisher = PqFinalityPublisherV1::new(signer, genesis, Default::default()).unwrap();
        assert!(!publisher.matches(chain.network_id(), &identity(&chain, 1)));
        let exchange = Arc::new(Exchange {
            owner: Mutex::new(Some(publisher)),
            requests: AtomicUsize::new(0),
            deliveries: Mutex::default(),
        });
        let mut worker = Worker::open(chain.network_id(), &peer, exchange.clone()).unwrap();
        worker.tick(chain.state(), || true).unwrap();
        assert_eq!(exchange.requests.load(Ordering::Relaxed), 0);
        chain.commit(Vec::new());
        worker.tick(chain.state(), || false).unwrap();
        assert_eq!(exchange.requests.load(Ordering::Relaxed), 0);
        worker.tick(chain.state(), || true).unwrap();
        assert!(worker.pending.is_some());
        worker.tick(chain.state(), || false).unwrap();
        assert_eq!(exchange.deliveries.lock().unwrap().len(), 1);
        worker.tick(chain.state(), || true).unwrap();
        assert!(worker.pending.is_none());
        assert_eq!(exchange.requests.load(Ordering::Relaxed), 1);
        let delivered = exchange.deliveries.lock().unwrap();
        assert_eq!(delivered.len(), 2);
        assert_eq!(delivered[0], delivered[1]);
    }
}
