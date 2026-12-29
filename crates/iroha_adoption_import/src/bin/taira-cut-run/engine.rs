//! The node's own consensus code, running among the four seats.
//!
//! This file starts it and hands it the two chosen transactions. It contains no rule of the
//! consensus. Threads that run after [`Running::start`]: those of the ordinary driver and the
//! executor, `sumeragi-ingress`, and the two workers of the network runtime.

use super::{
    Result,
    guard::Guard,
    limits::bodies,
    network::Mesh,
    pair::Pair,
    seat::Seat,
    signed::Signed,
    source::{Source, keep},
    store_copy::StoppedStore,
    vote::{Engine, Signer as _},
    watch::Watch,
};
use iroha_adoption_import::taira_cut::RunBlock;
use iroha_config::parameters::actual::Sumeragi;
use iroha_core::{
    queue::{ConfigLaneRouter, Error as Refusal, Queue, QueueLimits},
    state::State,
    sumeragi::{
        crypto::core_key,
        driver::DriverConfig,
        net::{P2pNet, spawn_ingress},
        node::{NodeConfig, RunningTairaCut, StartInputs},
    },
    tx::AcceptedTransaction,
};
use iroha_crypto::PublicKey;
use iroha_data_model::transaction::SignedTransaction;
use iroha_fs::PrivateDirectory;
use std::{net::SocketAddr, sync::Arc, thread::JoinHandle};

/// Where the consensus code keeps the files of this seat. It never learns RUN. The body store
/// makes its folder.
fn node_config(sumeragi: &Sumeragi) -> Result<NodeConfig> {
    Ok(NodeConfig {
        role: sumeragi.role,
        records_dir: sumeragi.records_dir.clone(),
        installation_log: sumeragi.installation_log.clone(),
        bodies_dir: bodies(&sumeragi.records_dir)?,
        local: sumeragi.local,
        // The key signed for this chain before. A missing record must stop it.
        assert_fresh_key: false,
        retired_keys: sumeragi.retired_keys.clone(),
    })
}

/// This seat in the running consensus.
pub(super) struct Running {
    instance: RunningTairaCut,
    ingress: JoinHandle<()>,
    mesh: Mesh,
    seat: Seat,
    /// The locks and the marks. They must outlive the instance, which signs.
    guard: Guard,
    watch: Arc<Watch>,
    /// The four keys in the form of the consensus code, in the order of the seats.
    keys: Vec<iroha_sumeragi::types::PublicKey>,
    state: Arc<State>,
    queue: Arc<Queue>,
    transactions: [SignedTransaction; 2],
    pair: Pair,
    committee: [PublicKey; 4],
    archived: u64,
    _store: StoppedStore,
}

impl Running {
    /// Connect to the other seats and start the ordinary driver with an empty queue.
    ///
    /// Nobody can call this without a [`Guard`], whose marks are on disk.
    ///
    /// **From here this seat signs**: timeouts at once, votes and proposals only after a
    /// transaction was handed in on some seat. Every signature follows a durable write of the
    /// live safety record, as in a node.
    pub(super) fn start(
        source: Source,
        seat: Seat,
        guard: Guard,
        signed: &Signed,
        addresses: &[SocketAddr; 4],
        run: &PrivateDirectory,
        pair: Pair,
    ) -> Result<Self> {
        let choices = signed.choices();
        let transactions = signed.transactions()?;
        let committee = choices.source.committee.clone();
        let keys = committee
            .iter()
            .map(core_key)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let watch = Arc::new(Watch::new(!signed.replaced().is_empty()));
        let queue = queue(&source)?;
        let mesh = Mesh::start(
            &seat,
            choices.source.network,
            &committee,
            addresses,
            run.path(),
        )?;
        let net = Arc::new(P2pNet::new(mesh.network.clone()));
        let subscription = net
            .subscribe(mesh.network.subscriber_queue_cap().get())
            .map_err(|_| "the private network stopped before the consensus started")?;
        let Source {
            prepared,
            state,
            store,
            ..
        } = source;
        let config = node_config(&seat.config.sumeragi)?;
        let instance = prepared.start(
            StartInputs {
                net,
                queue: Arc::clone(&queue),
                key_pair: seat.config.common.key_pair.clone(),
                beacon_signer: None,
                config,
                observer: watch.clone(),
                driver: DriverConfig::default(),
            },
            // Any block that carries another transaction than these two is invalid for this seat. It
            // finishes a block with a transaction of replaced choices only if it has a certificate.
            signed.allowed().present(),
            signed.allowed().earlier().to_vec(),
        )?;
        let ingress = match spawn_ingress(subscription, Arc::clone(&instance.ingress)) {
            Ok(thread) => thread,
            Err(error) => {
                instance.shutdown();
                return Err(error.into());
            }
        };
        Ok(Self {
            instance,
            ingress,
            mesh,
            seat,
            guard,
            watch,
            keys,
            state,
            queue,
            transactions,
            pair,
            committee,
            archived: choices.source.height,
            _store: store,
        })
    }

    /// Which of the two final blocks carry a transaction of replaced choices, in plain words.
    pub(super) fn old_transactions(&self) -> Vec<String> {
        let of = |height| -> Result<Vec<String>> {
            let found = self.pair.read(height)?;
            found.map_or_else(|| Ok(Vec::new()), |proof| self.pair.old_transaction(&proof))
        };
        let lines = self.pair.heights().into_iter().map(of);
        lines
            .flat_map(|lines| lines.unwrap_or_else(|error| vec![error.to_string()]))
            .collect()
    }

    /// Stop signing, close the network and remove the private copy.
    ///
    /// Nothing signs after the shutdown, so the marks get the last state of the record.
    pub(super) fn stop(self) {
        let Self {
            instance,
            ingress,
            mesh,
            seat,
            mut guard,
            archived,
            ..
        } = self;
        instance.shutdown();
        let ordered = guard.ordered();
        match seat
            .held(archived)
            .and_then(|held| guard.raise(held, ordered))
        {
            Ok(None) => {}
            Ok(Some(reason)) => diagnostic!("the marks of this seat are not complete: {reason}"),
            Err(error) => diagnostic!("the marks of this seat are not complete: {error}"),
        }
        drop(mesh);
        // The thread ends when the network has closed its queues.
        drop(ingress);
    }

    /// Stop after an error and leave the private copy on disk.
    ///
    /// The next `vote` reads the blocks after A from it. The leaked handle keeps the store
    /// open until the process ends a moment later, so nothing removes the folder.
    pub(super) fn abandon(self) {
        std::mem::forget(Arc::clone(&self.state));
        self.stop();
    }
}

impl Engine for Running {
    fn height(&self) -> Result<u64> {
        Ok(u64::try_from(self.state.view().height())?)
    }

    fn connected(&self) -> usize {
        self.mesh.connected(&self.committee, self.seat.position)
    }

    fn only_timeouts(&self) -> Result<()> {
        self.seat.only_timeouts(self.archived)
    }

    fn halted(&self) -> Option<String> {
        self.instance
            .driver
            .handle()
            .halted()
            .map(|reason| format!("{reason:?}"))
    }

    fn remember(&mut self, ordered: bool) -> Result<Option<String>> {
        let held = self.seat.held(self.archived)?;
        self.guard.raise(held, ordered)
    }

    fn status(&self) -> String {
        let driver = self.instance.driver.handle();
        let mut line = driver.status().map_or_else(
            || "consensus: it starts".to_owned(),
            |status| {
                let leader = status
                    .leader
                    .and_then(|leader| self.keys.iter().position(|key| *key == leader))
                    .map_or_else(|| "not known yet".to_owned(), |seat| (seat + 1).to_string());
                let mut line = format!(
                    "consensus: height {} view {}, leader seat {leader}",
                    status.height, status.view
                );
                if let Some(view) = status.high_qc_view {
                    line += &format!(", three seats prepared a block in view {view}");
                }
                if status.abstaining || status.unanchored {
                    line += ", THIS SEAT DOES NOT VOTE";
                }
                line
            },
        );
        if driver.ingress_drops() > 0 {
            line += ", messages were dropped";
        }
        if let Some(seen) = self.watch.line() {
            line += ". ";
            line += &seen;
        }
        line
    }

    fn hand_in(&mut self, position: usize) -> Result<()> {
        let transaction = self.transactions[position].clone();
        put(&self.queue, &self.state, transaction)?.map_or(Ok(()), in_place)?;
        self.instance.transactions_available();
        Ok(())
    }

    fn keep(&mut self, height: u64) -> Result<RunBlock> {
        keep(&self.state, &self.pair, height)
    }
}

/// Whether the queue refuses a transaction only because it is there or already in a block.
///
/// Both happen to a right seat: the block became final while this seat stored the one before.
fn in_place(refusal: Refusal) -> Result<()> {
    match refusal {
        Refusal::IsInQueue | Refusal::InBlockchain => Ok(()),
        refusal => Err(refused(&refusal).into()),
    }
}

fn refused(refusal: &Refusal) -> String {
    format!("the queue refuses it ({refusal})")
}

/// Hand one transaction to a queue, as a node does with one of a client. Returns the refusal of
/// the queue, if it has one.
///
/// This is the only way into a queue in this program: [`admit`] uses it before the order, and
/// [`Running::hand_in`] after it. So the rules that count after the order are asked before it.
fn put(queue: &Queue, state: &State, transaction: SignedTransaction) -> Result<Option<Refusal>> {
    let parameters = state.transaction_admission_parameters();
    let accepted = AcceptedTransaction::accept(
        transaction,
        state.network_id_ref(),
        parameters.sumeragi().max_clock_drift(),
        parameters.transaction(),
        parameters.require_crypto_policy()?,
    )
    .map_err(|error| format!("it is not valid any more ({error})"))?;
    Ok(queue
        .push_with_lane_with_state(accepted, state)
        .err()
        .map(|failure| failure.err))
}

/// Ask before the order whether the queue of this seat takes both transactions. `done` new blocks
/// are final, and their transactions are not asked.
///
/// The trials of `check` execute the transactions without a queue. So its rules would be asked for
/// the first time after the order: the lifetime, the size, the runtime selection, the rights, the
/// fees and the lane. This makes the same empty queue as [`Running::start`], from the State at A,
/// and drops it. Nothing is sent, and no consensus runs.
pub(super) fn admit(
    source: &Source,
    transactions: [SignedTransaction; 2],
    done: usize,
) -> Result<()> {
    let queue = queue(source)?;
    fill(transactions, done, |transaction| {
        put(&queue, &source.state, transaction)
    })
}

/// Hand in every transaction whose block is not final, in the order of the blocks, with `put`. All
/// of them stay in **one** queue, which counts them together: for each account, by their size, and
/// by the fees that their payer must hold. A test has no State, so it brings its own `put`.
///
/// A transaction that is in an old block already is refused too: no new block could carry it.
pub(super) fn fill(
    transactions: [SignedTransaction; 2],
    done: usize,
    mut put: impl FnMut(SignedTransaction) -> Result<Option<Refusal>>,
) -> Result<()> {
    for (block, transaction) in ["A+1", "A+2"].into_iter().zip(transactions).skip(done) {
        put(transaction)
            .and_then(|refusal| refusal.map_or(Ok(()), |refusal| Err(refused(&refusal).into())))
            .map_err(|error| {
                format!(
                    "this seat cannot hand in the transaction for {block}: {error}. If the other \
                     seats can, compare `nexus` in SEAT_CONFIG with theirs. If no seat can, this \
                     block would never come after the order. Then the owner signs other \
                     transactions, and the four validators sign new choices with them"
                )
            })?;
    }
    Ok(())
}

/// An empty queue under the lane rules of the State at A, as a node builds it.
fn queue(source: &Source) -> Result<Arc<Queue>> {
    let state = &source.state;
    let nexus = state.nexus_snapshot();
    let router = ConfigLaneRouter::new(
        nexus.routing_policy.clone(),
        nexus.dataspace_catalog.clone(),
        nexus.lane_catalog.clone(),
    );
    let queue = Queue::from_config_with_router_limits_and_catalogs(
        source.settings.queue,
        source.events.clone(),
        Arc::new(router),
        QueueLimits::from_nexus(&nexus),
        &Arc::new(nexus.lane_catalog.clone()),
        &Arc::new(nexus.dataspace_catalog.clone()),
        None,
    );
    let installed = state.lane_manifests.read().clone();
    let manifests = state.lane_manifests_with_committed_catalog(&installed, &nexus)?;
    queue.install_materialized_lane_manifests_with_state(
        &manifests,
        state,
        &nexus.lane_catalog,
        &nexus.governance,
    )?;
    Ok(Arc::new(queue))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Finding 3 of the review. Every other reason stays a refusal, which `vote` prints.
    #[test]
    fn a_transaction_that_is_there_already_is_no_refusal() {
        in_place(Refusal::InBlockchain).unwrap();
        in_place(Refusal::IsInQueue).unwrap();
        for other in [Refusal::Expired, Refusal::Full] {
            let reason = in_place(other).unwrap_err().to_string();
            assert!(reason.starts_with("the queue refuses it"), "{reason}");
        }
    }

    /// Ruling 88. The question before the order and the hand-in after it have one list of rules.
    /// No test here has a State, so this one reads the text of the file.
    #[test]
    fn the_file_has_one_way_into_a_queue() {
        let (program, _) = include_str!("engine.rs").split_once("mod tests {").unwrap();
        let count = |text: &str| program.matches(text).count();
        for once in [
            "AcceptedTransaction::accept(",
            ".push_with_lane",
            "Queue::from_config",
        ] {
            assert_eq!(count(once), 1, "{once}");
        }
        // The function itself, and one call before the order and one after it.
        assert_eq!(count(" put(&"), 2);
        assert_eq!(count("= queue(&source)?") + count("= queue(source)?"), 2);
    }

    /// Findings 47 and 60. The driver gets the folder in which `locked.rs` looks for the bodies,
    /// and a missing record of this key stops it.
    #[test]
    fn the_driver_keeps_the_bodies_beside_the_records() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().canonicalize().unwrap();
        let settings = Sumeragi {
            records_dir: root.join("records"),
            installation_log: root.join("installation.log"),
            ..Sumeragi::default()
        };
        // Without the records nothing starts, and no folder is made.
        assert!(node_config(&settings).is_err());
        std::fs::create_dir(&settings.records_dir).unwrap();
        let config = node_config(&settings).unwrap();
        assert_eq!(config.role, settings.role);
        assert_eq!(config.bodies_dir, bodies(&settings.records_dir).unwrap());
        assert_eq!(config.bodies_dir, root.join("records.taira-cut-run.bodies"));
        assert_eq!(config.records_dir, settings.records_dir);
        assert_eq!(config.installation_log, settings.installation_log);
        assert!(!config.assert_fresh_key);
    }
}
