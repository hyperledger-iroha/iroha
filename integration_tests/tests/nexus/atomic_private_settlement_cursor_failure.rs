//! Block just the release cursor's temporary path on one disposable validator.
//! The real payment must survive the worker failure and recover without resubmission.
use super::*;
use iroha_test_network::PeerLifecycleEvent;
use std::{
    fs,
    io::{Read as _, Seek as _, SeekFrom},
};

const CURSOR: &str = "applied-block-cursor.json";
const TORII_EXIT: &[u8] = b"[supervisor child=torii reason=server_exit_failed]";

// Never infer a cursor failure from a lost connection or a stopped PID. Require
// the original run's exit status and supervisor diagnostic as well as the exact
// on-disk cut. A missing or incomplete diagnostic leaves the test inconclusive.
fn require_torii_exit(code: Option<i32>, path: &Path) -> Result<()> {
    ensure!(code == Some(1), "expected a failed Torii process exit");
    let mut log = fs::File::open(path)?;
    let size = log.metadata()?.len();
    log.seek(SeekFrom::Start(size.saturating_sub(64 * 1024)))?;
    let mut tail = Vec::new();
    log.take(64 * 1024).read_to_end(&mut tail)?;
    ensure!(
        tail.split(|b| *b == b'\n').any(|line| line == TORII_EXIT),
        "missing failed-exit supervisor diagnostic"
    );
    Ok(())
}

#[derive(Debug, Eq, PartialEq)]
struct ParkedJob {
    path: PathBuf,
    bytes: Vec<u8>,
}

impl ParkedJob {
    fn read(root: &Path) -> Result<Self> {
        let mut queue = fs::read_dir(root.join("queue"))?;
        let item = queue
            .next()
            .transpose()?
            .ok_or_else(|| eyre!("missing parked job"))?;
        ensure!(
            item.file_type()?.is_file() && queue.next().is_none(),
            "wrong parked job inventory"
        );
        let path = item.path();
        let mut bytes = Vec::new();
        fs::File::open(&path)?
            .take(16 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            !bytes.is_empty() && bytes.len() <= 16 * 1024,
            "wrong job size"
        );
        Ok(Self { path, bytes })
    }

    fn require_published(&self, root: &Path, cursor: &Value, expected: &Value) -> Result<()> {
        ensure!(
            cursor == expected,
            "wrong release cursor before acknowledgement"
        );
        ensure!(
            Self::read(root)? == *self,
            "parked job changed before acknowledgement"
        );
        Ok(())
    }
}

// The local bytes become evidence only when that same validator serves them in
// an authenticated chain. A different voter may have a different valid signer set.
pub(super) fn stopped_wire(peer: &NetworkPeer, height: u64, at: u64) -> Result<Vec<u8>> {
    use iroha_core::kura::{BlockIndex, BlockStore};
    use iroha_data_model::block::consensus::MAX_EXECUTED_BLOCK_WIRE_BYTES;
    let journal = peer.kura_store_dir().join("blocks/canonical");
    let mut store = BlockStore::open_read_only(&journal)?;
    ensure!(
        store.read_index_count()? == height && height > 1 && (1..=height).contains(&at),
        "wrong stopped tip"
    );
    let mut slot = BlockIndex::default();
    store.read_block_indices(at - 1, std::slice::from_mut(&mut slot))?;
    ensure!(
        (1..=MAX_EXECUTED_BLOCK_WIRE_BYTES).contains(&slot.length),
        "invalid stored frame length"
    );
    let mut wire = vec![0; usize::try_from(slot.length)?];
    store.read_block_data(slot.start, &mut wire)?;
    Ok(wire)
}

fn require_extension(
    before: &[PeerPrefix],
    after: &[PeerPrefix],
    owner: usize,
    wire: &[u8],
    height: u64,
) -> Result<()> {
    ensure!(
        height > 2
            && owner < 12
            && !wire.is_empty()
            && same_complete_prefixes(before, before, height - 1)
            && same_complete_prefixes(after, after, height)
            && before
                .iter()
                .zip(after)
                .all(|(prior, next)| next.0.starts_with(&prior.0))
            && after[owner].0.last().is_some_and(|last| last == wire),
        "restarted validator changed its wire or a voter changed its certified history"
    );
    Ok(())
}

impl Device {
    pub(in super::super) fn interrupt_release(
        &self,
        case: &LiveCase<'_>,
        tx: &SignedTransaction,
        previous: &BlockHeader,
        before: &DeadlineHistory,
    ) -> Result<(Delivery, CertifiedSettlement)> {
        let network = case.network;
        let rt = case.runtime;
        let height = previous
            .height()
            .get()
            .checked_add(1)
            .ok_or_else(|| eyre!("height overflow"))?;
        let before = &before.0;
        // Reuse the authenticated deadline snapshot from the prior restart.
        // No history fetch runs between signing and submission.
        ensure!(
            same_complete_prefixes(before, before, previous.height().get()),
            "incomplete prior prefixes"
        );
        let owner = process_peer(network, self.owner);
        let pid = rt
            .block_on(owner.process_id())
            .ok_or_else(|| eyre!("no notification owner"))?;
        let run = owner
            .live_log_run()
            .ok_or_else(|| eyre!("no active log run"))?;
        let log = owner
            .latest_stderr_log_path()
            .ok_or_else(|| eyre!("missing owner log"))?;
        ensure!(
            log.ends_with(format!("run-{run}-stderr.log")),
            "wrong owner log"
        );
        let mut events = owner.events();
        require_retired(&self.root, previous)?;
        let prior_cursor = notification::read_record(&self.root.join(CURSOR), 1024)?;
        let blocker = self.root.join(CURSOR).with_extension("json.tmp");
        // Match the Torii unit fixture. Leave the signed history and the durable cursor intact.
        fs::create_dir(&blocker)?;
        let exited = (|| -> Result<_> {
            case.sponsor.submit_transaction_and_wait(tx)?;
            rt.block_on(async {
                tokio::time::timeout(FINALITY_TIMEOUT, async {
                    loop {
                        tokio::select! {
                            biased;
                            _ = self.listener.accept() => return Err(eyre!("dispatch before cursor publication")),
                            event = events.recv() => match event? {
                                PeerLifecycleEvent::Terminated { status } => return Ok(status),
                                PeerLifecycleEvent::BlockApplied { .. } => {}
                                _ => return Err(eyre!("unexpected lifecycle event before cursor failure")),
                            }
                        }
                    }
                }).await?
            })
        })();
        fs::remove_dir(&blocker)?;
        let status = exited?;
        // The exit was observed first. Collect that completed run before reusing the slot.
        ensure!(
            rt.block_on(owner.shutdown_if_started()) && rt.block_on(owner.process_id()).is_none(),
            "failed to collect exited notification owner"
        );
        let cut = (|| -> Result<_> {
            require_torii_exit(status.code(), &log)?;
            notification::wait_cursor(&self.root, previous, Instant::now())?;
            ensure!(
                notification::read_record(&self.root.join(CURSOR), 1024)? == prior_cursor,
                "changed deadline cursor"
            );
            let parked = ParkedJob::read(&self.root)?;
            let wire = stopped_wire(owner, height, height)?;
            let block = iroha_data_model::block::decode_framed_signed_block(&wire)?;
            ensure!(
                block.header().height().get() == height && block.encode_wire()? == wire,
                "noncanonical stopped release block"
            );
            ensure!(
                matches!(block.external_entrypoints_slice(), [input] if input.hash()==tx.hash_as_entrypoint()),
                "stopped release block is not this payment"
            );
            // The stopped owner has already persisted the job. Exercise the
            // original push files under a distinct, history-only State budget.
            // The real process must still reopen and authenticate this prefix.
            let genesis = stopped_wire(owner, height, 1)?;
            let state = capacity_read::recovered_state(
                &network.chain_id(),
                network.network_id(),
                &network.genesis().0,
                &genesis,
                &before[self.owner].0,
                &wire,
            )?;
            let torii_dir = self
                .root
                .parent()
                .ok_or_else(|| eyre!("missing Torii data directory"))?;
            iroha_torii::test_utils::verify_parked_push_worker(Arc::new(state), torii_dir)?;
            ensure!(
                ParkedJob::read(&self.root)? == parked
                    && notification::read_record(&self.root.join(CURSOR), 1024)? == prior_cursor,
                "worker did not preserve the original interrupted payment"
            );
            Ok((parked, wire, notification::cursor(&block.header())))
        })();
        // Arm the only listener before restarting. An unverified cut never receives an ack.
        let delivery = cut.and_then(|(parked, wire, expected)| {
            let root = self.root.clone();
            let delivery = self.listen_once(case, tx, height, move |cursor| {
                parked.require_published(&root, cursor, &expected)
            })?;
            Ok((delivery, wire))
        });
        let layers = network.config_layers_for_peer(owner).collect::<Vec<_>>();
        let deadline = StatusDeadlineV1::restart_from_now()?;
        rt.block_on(async {
            tokio::time::timeout_at(deadline.at.into(), owner.start_checked(layers.iter(), None))
                .await
        })??;
        let new_pid = rt
            .block_on(owner.process_id())
            .ok_or_else(|| eyre!("missing replacement"))?;
        ensure!(pid != new_pid, "notification owner did not restart");
        bounded_peer_status_v1(
            rt,
            owner,
            self.owner,
            ExpectedChildV1::replacement(new_pid),
            deadline,
        )?;
        let (delivery, wire) = delivery?;
        let decision = wait_for_identical_settlement_finality(network, *tx.hash().as_ref())?;
        let resumed = PaymentHistory::read(network, self.owner, tx, &decision)?;
        require_extension(before, &resumed.peers, self.owner, &wire, height)?;
        eprintln!(
            "APS_PARKED_WORKER owner={} target={} payment={height} body_reads=1 foreign_pending=1 original_refund_bytes=1 same_task_refused_again=1 stopped=1",
            self.owner,
            previous.height()
        );
        eprintln!(
            "APS_CURSOR_RECOVERY owner={} old_pid={pid} new_pid={new_pid} cursor={} payment={height} parked=1 verified_prefixes=12",
            self.owner,
            previous.height()
        );
        Ok((delivery, decision))
    }
}

#[test]
fn publication_requires_original_queued_bytes_and_exact_cursor() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let queue = root.join("queue");
    fs::create_dir(&queue)?;
    assert!(ParkedJob::read(root).is_err());
    let job = queue.join("job.json");
    fs::write(&job, b"original")?;
    let parked = ParkedJob::read(root)?;
    let cursor = norito::json!({"height":8, "block_hash":"a"});
    let wrong = norito::json!({"height":8, "block_hash":"b"});
    parked.require_published(root, &cursor, &cursor)?;
    assert!(parked.require_published(root, &wrong, &cursor).is_err());
    fs::write(&job, b"replaced")?;
    assert!(parked.require_published(root, &cursor, &cursor).is_err());
    fs::write(&job, b"original")?;
    let extra = queue.join("extra.json");
    fs::copy(&job, &extra)?;
    assert!(ParkedJob::read(root).is_err());
    fs::remove_file(&job)?;
    assert!(parked.require_published(root, &cursor, &cursor).is_err());
    fs::write(&extra, vec![0; 16 * 1024 + 1])?;
    assert!(ParkedJob::read(root).is_err());
    Ok(())
}

#[test]
fn failed_torii_exit_requires_exact_status_and_diagnostic() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let log = temp.path().join("stderr.log");
    fs::write(
        &log,
        b"[supervisor child=torii reason=server_start_failed]\n",
    )?;
    assert!(require_torii_exit(Some(1), &log).is_err());
    fs::write(&log, TORII_EXIT)?;
    assert!(require_torii_exit(Some(0), &log).is_err());
    assert!(require_torii_exit(None, &log).is_err());
    require_torii_exit(Some(1), &log)?;
    Ok(())
}

#[test]
fn released_prefix_preserves_all_prior_wires_and_owners_stopped_wire() -> Result<()> {
    let before = (0..12)
        .map(|i| PeerPrefix(vec![vec![i]]))
        .collect::<Vec<_>>();
    let after = (0..12)
        .map(|i| PeerPrefix(vec![vec![i], vec![i + 12]]))
        .collect::<Vec<_>>();
    require_extension(&before, &after, 4, &[16], 3)?;
    assert!(require_extension(&before, &after, 4, &[17], 3).is_err());
    assert!(require_extension(&before, &after, 12, &[16], 3).is_err());
    assert!(require_extension(&before, &after, 4, &[16], 4).is_err());
    assert!(require_extension(&before[..11], &after, 4, &[16], 3).is_err());
    for i in 0..12 {
        let mut changed = after.clone();
        changed[i].0[0].push(0);
        assert!(require_extension(&before, &changed, 4, &[16], 3).is_err());
    }
    Ok(())
}
