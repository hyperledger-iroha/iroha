//! Supervised publication of PQ execution certificates from a running validator.
//! Release State before transport callbacks and retain one outstanding delivery
//! on failure. Only public vote frames enter through the transport boundary.

use super::{
    PqSigningErrorV1, PqVoteCollectorV1, PqVoteErrorV1, ProofError, SumeragiFinalityProof,
    archive::PqArchivedDecisionV1,
    publisher::{PqFinalityPublisherV1, PqPublisherErrorV1, PqPublisherStepV1},
};
use crate::{
    snapshot::StartupRecovery,
    state::{GameSessionProofRetentionV1, NativeExecutionTip, State, StateReadOnly},
    sumeragi::node::NodeIdentity,
};
use iroha_allocation::AllocationRefusal;
use iroha_data_model::{
    NetworkId,
    sumeragi_finality::{
        pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
        taira_history::TairaOriginV1,
    },
};
use iroha_fs::PrivateDirectory;
use iroha_futures::supervisor::{Child, OnShutdown, ShutdownSignal};
use ivm::error::ExecutionDeferral;
use std::{num::NonZeroUsize, sync::Arc, time::Duration};

/// Original height-one proof selected before opening signing custody. Current
/// genesis is recovered from the local execution prefix. Taira archive mode uses
/// a separately pinned original proof bound to the recovered durable header.
/// A successor authenticates its result before any execution vote is possible.
pub struct RecoveredGenesisV1 {
    /// Network of the recovered State.
    pub network: NetworkId,
    /// Chain label of the recovered State.
    pub chain: String,
    /// Original height-one proof of the selected network.
    pub proof: SumeragiFinalityProof,
}

impl RecoveredGenesisV1 {
    fn staged_taira(
        view: &impl StateReadOnly,
        proof: SumeragiFinalityProof,
    ) -> Result<Self, PqSigningErrorV1> {
        if view.network_id().as_bytes() != &TAIRA_NETWORK_ID_V1
            || view.chain_id().as_ref() != TAIRA_CHAIN_ID_V1
            || proof.height() != 1
        {
            return Err(PqSigningErrorV1::Source);
        }
        TairaOriginV1::authenticate(&proof)?;
        super::require_durable(view, NonZeroUsize::MIN, &proof)?;
        Ok(Self {
            network: *view.network_id(),
            chain: view.chain_id().as_ref().to_owned(),
            proof,
        })
    }

    #[cfg(test)]
    pub(super) fn read(view: &impl StateReadOnly) -> Result<Self, PqSigningErrorV1> {
        Self::read_while(view, &|| true)
    }

    #[inline(never)]
    fn read_while(
        view: &impl StateReadOnly,
        ready: &dyn Fn() -> bool,
    ) -> Result<Self, PqSigningErrorV1> {
        // Genesis has no QC. Authenticate its result through the State tip
        // separately from the signed proposal and the portable projection.
        let (decision, proof) = {
            let chain = super::CertifiedChain::new(view).map_err(ProofError::from)?;
            super::super::attestation_genesis_proof(&chain)?
        };
        let mut genesis = None;
        view.canonical_history()
            .visit_executed_backwards_from_checkpoints(
                NonZeroUsize::MIN,
                NonZeroUsize::MIN,
                |_, _| super::require_ready(ready),
                |receipt| {
                    genesis = Some(receipt);
                    Ok(core::ops::ControlFlow::Break(()))
                },
            )
            .map_err(super::native_read_error)?;
        let receipt = genesis.ok_or(PqSigningErrorV1::Source)?;
        if receipt.block_hash() != decision.block_hash
            || receipt.core_hash() != decision.core_hash
            || receipt.result() != decision.result
        {
            return Err(PqSigningErrorV1::Source);
        }
        super::require_durable(view, NonZeroUsize::MIN, &proof)?;
        Ok(Self {
            network: *view.network_id(),
            chain: view.chain_id().as_ref().to_owned(),
            proof,
        })
    }
}

/// Deployment-owned private signer and public vote transport.
///
/// These operations run outside consensus. Bound local I/O time, queue sizes
/// and response lengths. Never take a signing key, initial roster or transition
/// plan from the public vote transport.
pub trait PqFinalityRuntimeV1: Send + Sync {
    /// Attach public beacon evidence to the original State before native replay.
    /// This must not open signing custody, select a roster or commission a publisher.
    /// Deployments without an inbox need no additional provisioning.
    ///
    /// # Errors
    /// An enrolled public source cannot be opened or attached safely.
    fn attach_beacon_inbox(&self, _state: &State) -> std::io::Result<()> {
        Ok(())
    }

    /// Explicitly enrolled, operator-staged Taira proof directory. Other
    /// profiles always recover genesis from the current native history.
    ///
    /// # Errors
    /// An enrolled directory or its profile is missing or unsafe.
    fn taira_history(&self) -> std::io::Result<Option<PrivateDirectory>> {
        Ok(None)
    }

    /// Take the optional local session proof export plan once, after authenticated
    /// recovery and signer commissioning. Proof storage cannot select a decision
    /// or a vote and is independent of publication acknowledgements.
    fn game_session_retention(&self) -> Option<GameSessionProofRetentionV1> {
        None
    }

    /// Reopen the previously commissioned signer and independently pinned prefix.
    ///
    /// # Errors
    /// Refuse a missing signing record or any custody or provisioning mismatch.
    fn open(
        &self,
        genesis: &RecoveredGenesisV1,
        identity: &NodeIdentity,
    ) -> std::io::Result<PqFinalityPublisherV1>;

    /// Read the bounded local public beacon sideframe outside the State view.
    /// Return `Ok(None)` only for absence. The worker waits for a required
    /// frame on subsequent polls and never requests votes while it is missing.
    ///
    /// # Errors
    /// Refuse unsafe files or an unavailable enrolled evidence source.
    fn beacon(&self, _network: NetworkId, _height: u64) -> std::io::Result<Option<Vec<u8>>> {
        Ok(None)
    }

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

// Only unfinished, retryable reads may defer publication until the next
// poll. Permanent policy refusals, custody errors and invalid proofs must
// still stop this commissioned worker.
fn attempt<T>(result: Result<T, impl Into<PqPublisherErrorV1>>) -> Result<Option<T>, ()> {
    let error = match result {
        Ok(value) => return Ok(Some(value)),
        Err(error) => error.into(),
    };
    let signing = match error {
        PqPublisherErrorV1::Local(local)
        | PqPublisherErrorV1::Quorum(PqVoteErrorV1::Signing(local)) => local,
        PqPublisherErrorV1::Quorum(PqVoteErrorV1::Finality(error)) => {
            PqSigningErrorV1::Finality(error)
        }
        _ => return Err(()),
    };
    let proof = match signing {
        PqSigningErrorV1::Native(error) => error,
        PqSigningErrorV1::Finality(error) => ProofError::from(error),
        _ => return Err(()),
    };
    let ProofError::Deferred(local) = proof else {
        return Err(());
    };
    if matches!(
        local.allocation_refusal(),
        Some(AllocationRefusal::DemandOverflow | AllocationRefusal::ExceedsLimit { .. })
    ) {
        return Err(());
    }
    match local.reason() {
        ExecutionDeferral::AllocationUnavailable
        | ExecutionDeferral::ActiveMemoryCapacity
        | ExecutionDeferral::CanonicalHistoryCapacity
        | ExecutionDeferral::NativeVerificationMemoryUnavailable
        | ExecutionDeferral::VerificationCancelled => Ok(None),
        _ => Err(()),
    }
}

struct Worker {
    network: NetworkId,
    runtime: Arc<dyn PqFinalityRuntimeV1>,
    publisher: PqFinalityPublisherV1,
    history: Option<PrivateDirectory>,
    pending: Option<PqPublisherStepV1>,
}

impl Worker {
    // Called only after authenticated startup. Reading the staged archive
    // never repairs, replaces or bypasses the node's own State recovery.
    fn recover(
        state: &State,
        identity: &NodeIdentity,
        runtime: &Arc<dyn PqFinalityRuntimeV1>,
        ready: &dyn Fn() -> bool,
    ) -> Result<Option<Self>, ()> {
        let Ok(view) = state.try_view_once() else {
            return Ok(None);
        };
        if view.block_hashes().is_empty()
            || view.kura().exact_durable_blocks_count().map_err(|_| ())? == 0
            || !ready()
        {
            return Ok(None);
        }
        let taira = view.network_id().as_bytes() == &TAIRA_NETWORK_ID_V1
            && view.chain_id().as_ref() == TAIRA_CHAIN_ID_V1;
        let (view, source) = if taira {
            drop(view);
            let source = if let Some(history) = runtime.taira_history().map_err(|_| ())? {
                let proof = PqArchivedDecisionV1::read_staged_taira(&history, 1).map_err(|_| ())?;
                Some((history, proof))
            } else {
                None
            };
            let Ok(view) = state.try_view_once() else {
                return Ok(None);
            };
            (view, source)
        } else {
            (view, None)
        };
        let (genesis, staged) = if let Some((history, proof)) = source {
            let tip = view.native_execution_tip().ok_or(())?;
            (
                RecoveredGenesisV1::staged_taira(&view, proof),
                Some((history, tip)),
            )
        } else {
            (RecoveredGenesisV1::read_while(&view, ready), None)
        };
        drop(view);
        let Some(genesis) = attempt(genesis)? else {
            return Ok(None);
        };
        if !ready() {
            return Ok(None);
        }
        Self::open(&genesis, identity, Arc::clone(runtime), staged)
            .map(Some)
            .ok_or(())
    }

    fn open(
        genesis: &RecoveredGenesisV1,
        identity: &NodeIdentity,
        runtime: Arc<dyn PqFinalityRuntimeV1>,
        staged: Option<(PrivateDirectory, NativeExecutionTip)>,
    ) -> Option<Self> {
        let network = genesis.network;
        let publisher = runtime.open(genesis, identity).ok()?;
        if publisher.uses_taira_archive(2) != staged.is_some() {
            return None;
        }
        let history = if let Some((history, tip)) = staged {
            publisher.require_archive_origin(&genesis.proof, tip).ok()?;
            Some(history)
        } else {
            None
        };
        publisher.matches(network, identity).then_some(Self {
            network,
            runtime,
            publisher,
            history,
            pending: None,
        })
    }

    // Advance immediately only after durable acknowledgement of a complete
    // height. A local vote alone, failed delivery or deferral must back off.
    fn tick(&mut self, state: &State, ready: impl Fn() -> bool) -> Result<bool, ()> {
        if !ready() {
            return Ok(false);
        }
        if self.pending.is_none() {
            let height = self.publisher.next_height().ok_or(())?;
            {
                let Ok(view) = state.try_view_once() else {
                    return Ok(false);
                };
                if *view.network_id() != self.network {
                    return Err(());
                }
                if view
                    .native_execution_tip()
                    .is_none_or(|tip| tip.height() < height)
                {
                    return Ok(false);
                }
            }
            if !ready() {
                return Ok(false);
            }
            let beacon = self.runtime.beacon(self.network, height).map_err(|_| ())?;
            // Recovery can expose a committed tip before the corresponding
            // sideframe is indexed. Back off for one poll on absence alone.
            // Any present bytes still go through full verification below.
            if beacon.is_none() && self.publisher.required_beacon_height() == Some(height) {
                return Ok(false);
            }
            let frames = if self.publisher.native_history(height) {
                Vec::new()
            } else {
                self.runtime.votes(self.network, height)
            };
            // Historical native proofs remain separate from public PQ evidence.
            let staged = if self.publisher.uses_taira_archive(height) {
                let history = self.history.as_ref().ok_or(())?;
                Some(PqArchivedDecisionV1::read_staged_taira(history, height).map_err(|_| ())?)
            } else {
                None
            };
            let incoming = frames
                .iter()
                .take(31)
                .filter(|frame| (1..=PqVoteCollectorV1::MAX_FRAME_BYTES).contains(&frame.len()))
                .map(Vec::as_slice)
                .collect::<Vec<_>>();
            let Ok(view) = state.try_view_once() else {
                return Ok(false);
            };
            if !ready() {
                return Ok(false);
            }
            if *view.network_id() != self.network {
                return Err(());
            }
            let Some(step) = attempt(
                self.publisher
                    .step_while(&view, &incoming, staged, beacon, &ready),
            )?
            else {
                return Ok(false);
            };
            if step.local_frame.is_some() || step.advances() {
                self.pending = Some(step);
            }
        }
        if let Some(delivery) = &self.pending
            && ready()
            && self.runtime.publish(self.network, delivery)
        {
            let advanced = delivery.advances();
            self.pending = None;
            return Ok(advanced);
        }
        Ok(false)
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
            let mut retention = None;
            let mut catch_up = true;
            loop {
                tokio::select! {
                    biased;
                    () = recovery.failed() => break,
                    () = shutdown.receive() => break,
                    () = tokio::task::yield_now(), if catch_up => {}
                    () = tokio::time::sleep(Duration::from_millis(250)), if !catch_up => {}
                }
                let result = tokio::task::block_in_place(|| {
                    let ready = || recovery.is_ready() && !shutdown.is_sent();
                    if worker.is_none() {
                        let Some(opened) = Worker::recover(&state, &identity, &runtime, &ready)?
                        else {
                            return Ok(false);
                        };
                        worker = Some(opened);
                        if let Some(plan) = runtime.game_session_retention() {
                            match plan.start(&state) {
                                Ok(service) => retention = Some(service),
                                Err(error) => iroha_logger::error!(
                                    %error, "could not start keyed game session proof export"
                                ),
                            }
                        }
                    }
                    worker.as_mut().ok_or(())?.tick(&state, ready)
                });
                let Ok(advanced) = result else {
                    iroha_logger::error!(
                        "Sumeragi PQ finality publisher refused local execution or signing state"
                    );
                    break;
                };
                catch_up = advanced;
            }
            if let Some(service) = retention {
                service.shutdown().await;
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
        votes: Vec<Vec<u8>>,
    }

    impl PqFinalityRuntimeV1 for Exchange {
        fn open(
            &self,
            _: &RecoveredGenesisV1,
            _: &NodeIdentity,
        ) -> std::io::Result<PqFinalityPublisherV1> {
            self.owner
                .lock()
                .unwrap()
                .take()
                .ok_or_else(|| std::io::Error::other("already open"))
        }

        fn votes(&self, _: NetworkId, height: u64) -> Vec<Vec<u8>> {
            assert_eq!(height, 2);
            self.requests.fetch_add(1, Ordering::Relaxed);
            let mut votes = vec![vec![0; PqVoteCollectorV1::MAX_FRAME_BYTES + 1], vec![1; 4]];
            votes.extend(self.votes.iter().cloned());
            votes
        }

        fn publish(&self, _: NetworkId, step: &PqPublisherStepV1) -> bool {
            assert_eq!(step.height, 2);
            assert_eq!(step.finalized.is_some(), !self.votes.is_empty());
            let mut sent = self.deliveries.lock().unwrap();
            sent.push(step.local_frame.as_ref().unwrap().clone());
            sent.len() > 1
        }
    }

    #[test]
    fn recovery_gates_signing_and_unacknowledged_bytes_survive_retry() {
        exercise_delivery(false);
    }

    #[test]
    fn catch_up_only_after_acknowledged_finality_and_stop_between_heights() {
        exercise_delivery(true);
    }

    fn exercise_delivery(with_quorum: bool) {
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
        let source = RecoveredGenesisV1::read(&chain.state().view()).unwrap();
        assert_eq!(source.network, chain.network_id());
        assert_eq!(source.proof.height(), 1);
        let mut votes = Vec::new();
        if with_quorum {
            chain.commit(Vec::new());
            chain.commit(Vec::new());
            for (slot, key) in keys.iter().enumerate().take(3).skip(1) {
                let peer = PqFinalitySignerV1::create(
                    &dir.path().join(format!("peer-{slot}")),
                    chain.network_id(),
                    &identity(&chain, slot),
                    key.clone(),
                )
                .unwrap();
                let (_, frame) = peer
                    .sign_frame(&chain.state().view(), &genesis, None)
                    .unwrap();
                votes.push(frame);
            }
        }
        let publisher = PqFinalityPublisherV1::new(signer, genesis, Default::default()).unwrap();
        assert!(!publisher.matches(chain.network_id(), &identity(&chain, 1)));
        let exchange = Arc::new(Exchange {
            owner: Mutex::new(Some(publisher)),
            requests: AtomicUsize::new(0),
            deliveries: Mutex::default(),
            votes,
        });
        assert!(exchange.game_session_retention().is_none());
        assert!(
            RecoveredGenesisV1::staged_taira(&chain.state().view(), source.proof.clone()).is_err()
        );
        let runtime: Arc<dyn PqFinalityRuntimeV1> = exchange.clone();
        assert!(runtime.taira_history().unwrap().is_none());
        assert!(
            Worker::recover(chain.state(), &peer, &runtime, &|| false)
                .unwrap()
                .is_none()
        );
        let mut worker = Worker::recover(chain.state(), &peer, &runtime, &|| true)
            .unwrap()
            .unwrap();
        assert!(worker.history.is_none());
        if !with_quorum {
            assert!(!worker.tick(chain.state(), || true).unwrap());
            assert_eq!(exchange.requests.load(Ordering::Relaxed), 0);
            chain.commit(Vec::new());
        }
        let restarted = RecoveredGenesisV1::read(&chain.state().view()).unwrap();
        assert_eq!(restarted.proof, source.proof);
        assert_eq!(restarted.chain, source.chain);
        assert!(!worker.tick(chain.state(), || false).unwrap());
        assert_eq!(exchange.requests.load(Ordering::Relaxed), 0);
        assert!(!worker.tick(chain.state(), || true).unwrap());
        assert!(worker.pending.is_some());
        assert!(!worker.tick(chain.state(), || false).unwrap());
        assert_eq!(exchange.deliveries.lock().unwrap().len(), 1);
        assert_eq!(worker.tick(chain.state(), || true).unwrap(), with_quorum);
        assert!(worker.pending.is_none());
        assert!(!worker.tick(chain.state(), || false).unwrap());
        assert_eq!(exchange.requests.load(Ordering::Relaxed), 1);
        let delivered = exchange.deliveries.lock().unwrap();
        assert_eq!(delivered.len(), 2);
        assert_eq!(delivered[0], delivered[1]);
    }

    #[test]
    fn transient_capacity_defers_but_permanent_refusals_remain_fatal() {
        let pool = iroha_allocation::AllocationBudget::new(16);
        let held = pool.try_reserve_bytes(16).unwrap();
        let deferred = |refusal: AllocationRefusal| {
            PqSigningErrorV1::Native(ProofError::Deferred(refusal.into()))
        };
        let occupied = pool.try_reserve_bytes(1).err().unwrap();
        assert!(attempt::<()>(Err(deferred(occupied))).unwrap().is_none());
        drop(held);
        let too_large = pool.try_reserve_bytes(17).err().unwrap();
        for failure in [
            deferred(too_large),
            deferred(AllocationRefusal::DemandOverflow),
            PqSigningErrorV1::Native(ProofError::Deferred(
                ExecutionDeferral::LocalInvariantViolation.into(),
            )),
            PqSigningErrorV1::Conflict,
            PqSigningErrorV1::Record,
            PqSigningErrorV1::Identity,
            PqSigningErrorV1::Source,
        ] {
            assert!(attempt::<()>(Err(failure)).is_err());
        }
        assert!(attempt::<()>(Err(PqPublisherErrorV1::Quorum(PqVoteErrorV1::Signature))).is_err());
    }

    #[test]
    fn recovery_retries_decoder_pressure_and_stops_during_cold_history() {
        let mut chain = fixture();
        chain.commit(Vec::new());
        chain.commit(Vec::new());
        let view = chain.state().view();
        let deferred = norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64),
            || attempt(RecoveredGenesisV1::read(&view)),
        );
        assert!(deferred.unwrap().is_none());
        view.kura().history_checkpoints().clear();
        let checks = std::cell::Cell::new(0);
        let stopped = RecoveredGenesisV1::read_while(&view, &|| {
            checks.set(checks.get() + 1);
            checks.get() == 1
        });
        assert!(attempt(stopped).unwrap().is_none());
        assert_eq!(checks.get(), 2);
        assert_eq!(RecoveredGenesisV1::read(&view).unwrap().proof.height(), 1);
    }

    #[test]
    fn checkpoint_reuse_rereads_both_receipts_and_verifies_native_quorum() {
        use crate::sumeragi::{certified_chain::relation_counts, test_chain::Signers};

        let mut chain = fixture();
        chain.commit(Vec::new());
        chain.commit(Vec::new());
        let target = NonZeroUsize::new(2).unwrap();
        {
            let view = chain.state().view();
            let native = super::super::CertifiedChain::new(&view).unwrap();
            let mut metered_reads = 0;
            let original = native
                .certified_from_execution(target, |_, _| {
                    metered_reads += 1;
                    Ok(())
                })
                .unwrap();
            assert_eq!(metered_reads, 3);
            let mut local_reads = 0;
            let (reused, counts) = relation_counts::measure(|| {
                native.certified_from_execution_checkpoints(target, |_, _| {
                    local_reads += 1;
                    Ok(())
                })
            });
            let reused = reused.unwrap();
            assert_eq!(local_reads, 2);
            assert_eq!(counts.qcs, [2]);
            assert_eq!(original.block_hash(), reused.block_hash());
            assert_eq!(original.core_hash(), reused.core_hash());
            assert_eq!(original.result(), reused.result());
        }
        chain.corrupt_local_quorum_for_test(2, Signers::BelowQuorum);
        let view = chain.state().view();
        let refused = super::super::original_proof(&view, target, 2, &|| true);
        assert!(attempt(refused).is_err());
    }
}
