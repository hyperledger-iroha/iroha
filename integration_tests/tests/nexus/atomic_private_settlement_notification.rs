//! Watch one enrolled device across local validator restarts and public payment retries.
//! In the private observation case the sponsor owns the device while Prepare is
//! registered. Only after that certified cursor passes silently does the public
//! recipient enroll the same token. No payment is resubmitted.
#[path = "atomic_private_settlement_capacity_read.rs"]
mod capacity_read;
#[path = "atomic_private_settlement_cursor_failure.rs"]
mod cursor_failure;
#[path = "../support/rs16_paid_push.rs"]
mod paid_push;
use super::*;
use iroha_core::sumeragi::certified_chain::CertifiedBlock;
use norito::json::Value;
pub(super) use paid_push::configure;
use paid_push::notification;
use std::net::TcpListener;
use tokio::{io::AsyncWriteExt as _, task::JoinHandle};

pub(super) enum Delivery {
    Immediate(JoinHandle<Result<Value>>),
    Retry(Restart),
}

pub(super) struct Restart {
    owner: usize,
    probe: paid_push::Probe,
}

// The worker creates queue/ on its first job. Before that, require an
// intact push store and remember the exact empty layout across restart.
// After any delivery, wait_empty still requires the actual queue directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InitialQueue {
    Absent,
    Empty,
}

fn initial_queue(root: &std::path::Path) -> Result<InitialQueue> {
    ensure!(
        std::fs::symlink_metadata(root)?.is_dir(),
        "missing direct push store"
    );
    match std::fs::symlink_metadata(root.join("queue")) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(InitialQueue::Absent),
        Err(error) => Err(error.into()),
        Ok(entry) => {
            ensure!(entry.is_dir(), "invalid push queue directory");
            notification::wait_empty(root, Instant::now())?;
            Ok(InitialQueue::Empty)
        }
    }
}

#[test]
fn queue_shape_is_strict_before_first_delivery_and_after_acknowledgement() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let queue = root.join("queue");
    assert!(initial_queue(&root.join("missing")).is_err());
    assert_eq!(initial_queue(root)?, InitialQueue::Absent);
    assert!(notification::wait_empty(root, Instant::now()).is_err());
    std::fs::write(&queue, b"invalid")?;
    assert!(initial_queue(root).is_err());
    std::fs::remove_file(&queue)?;
    std::fs::create_dir(&queue)?;
    assert_eq!(initial_queue(root)?, InitialQueue::Empty);
    let job = queue.join("job.json");
    std::fs::write(&job, b"pending")?;
    assert!(initial_queue(root).is_err());
    assert!(notification::wait_empty(root, Instant::now()).is_err());
    std::fs::remove_file(job)?;
    notification::wait_empty(root, Instant::now())?;
    std::fs::remove_dir(queue)?;
    assert!(notification::wait_empty(root, Instant::now()).is_err());
    Ok(())
}

// Read the only token record without exposing its credentials in diagnostics.
fn enrolled_device(root: &Path, expected: &AccountId) -> Result<PathBuf> {
    let mut records = std::fs::read_dir(root.join("devices"))?;
    let record = records
        .next()
        .transpose()?
        .ok_or_else(|| eyre!("missing device"))?;
    ensure!(
        record.file_type()?.is_file() && records.next().is_none(),
        "unexpected device inventory"
    );
    let path = record.path();
    let value = notification::read_record(&path, 64 * 1024)?;
    let account = expected.to_string();
    ensure!(
        value.get("account_id").and_then(Value::as_str) == Some(account.as_str())
            && value.get("platform").and_then(Value::as_str) == Some("APNS"),
        "wrong notification owner or platform"
    );
    Ok(path)
}

pub(super) struct PrivateRegistration {
    owner: usize,
    pid: u32,
    root: PathBuf,
    device: PathBuf,
    queue: InitialQueue,
}

impl PrivateRegistration {
    pub(super) fn enroll(case: &LiveCase<'_>, owner: usize, parent: &BlockHeader) -> Result<Self> {
        let peer = process_peer(case.network, owner);
        let pid = case
            .runtime
            .block_on(peer.process_id())
            .ok_or_else(|| eyre!("missing sponsor daemon"))?;
        let root = notification::register(
            peer,
            case.runtime,
            parent,
            Instant::now() + FINALITY_TIMEOUT,
            &ALICE_ID,
            &ALICE_KEYPAIR,
        )?;
        Ok(Self {
            owner,
            pid,
            device: enrolled_device(&root, &ALICE_ID)?,
            queue: initial_queue(&root)?,
            root,
        })
    }

    fn require_same_daemon(&self, case: &LiveCase<'_>) -> Result<()> {
        let peer = process_peer(case.network, self.owner);
        ensure!(
            case.runtime.block_on(peer.process_id()) == Some(self.pid),
            "notification daemon changed before the public retry"
        );
        Ok(())
    }

    fn require_silent(
        &self,
        header: &BlockHeader,
        listener: &TcpListener,
        deadline: Instant,
    ) -> Result<()> {
        // No listener task accepts or acknowledges a request until the public
        // transaction. A request already sent remains visible in the backlog.
        notification::wait_cursor(&self.root, header, deadline)?;
        ensure!(
            enrolled_device(&self.root, &ALICE_ID)? == self.device,
            "sponsor device changed during registration"
        );
        ensure!(
            initial_queue(&self.root)? == self.queue,
            "private registration changed the delivery queue"
        );
        ensure!(
            matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
            "unexpected provider request during private registration"
        );
        Ok(())
    }

    pub(super) fn handoff(
        &self,
        case: &LiveCase<'_>,
        header: &BlockHeader,
        listener: TcpListener,
    ) -> Result<Device> {
        self.require_same_daemon(case)?;
        self.require_silent(header, &listener, Instant::now() + FINALITY_TIMEOUT)?;
        let device = Device::register(case, self.owner, listener, header)?;
        ensure!(
            device.root == self.root
                && enrolled_device(&device.root, &recipient()?)? == self.device,
            "recipient did not acquire the original token on the same daemon"
        );
        eprintln!(
            "APS_PRIVATE_REGISTRATION owner={} pid={} height={} requests=0 pending=0",
            self.owner,
            self.pid,
            header.height()
        );
        Ok(device)
    }
}

#[test]
fn private_silence_requires_covered_cursor_enrollment_and_no_pending_request() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let header = BlockHeader::new(NonZeroU64::new(3).unwrap(), None, None, 3_000, 0);
    let devices = root.join("devices");
    std::fs::create_dir(&devices)?;
    let device = devices.join("device.json");
    let enroll = |account: &AccountId| -> Result<()> {
        let value = norito::json!({"account_id": (account.to_string()), "platform": "APNS"});
        std::fs::write(&device, norito::json::to_vec(&value)?)?;
        Ok(())
    };
    enroll(&ALICE_ID)?;
    let watch = PrivateRegistration {
        owner: 1,
        pid: std::process::id(),
        root: root.to_path_buf(),
        device: enrolled_device(root, &ALICE_ID)?,
        queue: initial_queue(root)?,
    };
    let check = || watch.require_silent(&header, &listener, Instant::now());
    let cursor = root.join("applied-block-cursor.json");
    assert!(check().is_err());
    let wrong = BlockHeader::new(NonZeroU64::new(3).unwrap(), None, None, 3_001, 0);
    std::fs::write(
        &cursor,
        norito::json::to_vec(&notification::cursor(&wrong))?,
    )?;
    assert!(check().is_err());
    std::fs::write(
        &cursor,
        norito::json::to_vec(&notification::cursor(&header))?,
    )?;
    check()?;
    enroll(&recipient()?)?;
    assert!(check().is_err());
    enroll(&ALICE_ID)?;
    let queue = root.join("queue");
    std::fs::create_dir(&queue)?;
    assert!(check().is_err());
    std::fs::remove_dir(queue)?;
    check()?;
    let _request = std::net::TcpStream::connect(listener.local_addr()?)?;
    assert!(check().is_err());
    Ok(())
}

pub(super) struct Device {
    initial_queue: InitialQueue,
    owner: usize,
    root: PathBuf,
    parent: BlockHeader,
    listener: Arc<tokio::net::TcpListener>,
}

impl Device {
    pub(super) fn register(
        case: &LiveCase<'_>,
        owner: usize,
        listener: TcpListener,
        parent: &BlockHeader,
    ) -> Result<Self> {
        let root = notification::register(
            process_peer(case.network, owner),
            case.runtime,
            parent,
            Instant::now() + FINALITY_TIMEOUT,
            &recipient()?,
            &recipient_key()?,
        )?;
        let listener = case
            .runtime
            .block_on(async { tokio::net::TcpListener::from_std(listener) })?;
        Ok(Self {
            initial_queue: initial_queue(&root)?,
            owner,
            root,
            parent: parent.clone(),
            listener: Arc::new(listener),
        })
    }

    pub(super) fn check_restart(&self) -> Result<()> {
        notification::wait_cursor(&self.root, &self.parent, Instant::now())?;
        ensure!(
            initial_queue(&self.root)? == self.initial_queue,
            "restart changed the pre-payment push queue"
        );
        Ok(())
    }

    pub(super) fn reopen_after_release(
        &self,
        case: &LiveCase<'_>,
        transaction: &SignedTransaction,
        decision: &CertifiedSettlement,
        check_reader: bool,
        verify_released: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let network = case.network;
        let rt = case.runtime;
        let header = &decision.block_header;
        let height = header.height().get();
        let original = PaymentHistory::read(network, self.owner, transaction, decision)?;
        let stopped = stop_peer_for_quorum_progress(network, rt, self.owner, 3)?;
        // An initial replay could otherwise conceal a lost cursor or a resurrected
        // job. Always restore the signer before reporting a failed observation.
        let stopped_cut = require_retired(&self.root, header).and_then(|()| {
            check_reader
                .then(|| cursor_failure::stopped_wire(process_peer(network, self.owner), height, 1))
                .transpose()
        });
        restart_quorum_progress_peer(network, rt, stopped)?;
        let genesis = stopped_cut?;
        require_retired(&self.root, header)?;
        let recovered =
            wait_for_identical_settlement_finality(network, *transaction.hash().as_ref())?;
        ensure!(
            recovered.same_decision(decision),
            "reopening changed the release payment decision"
        );
        let resumed = PaymentHistory::read(network, self.owner, transaction, decision)?;
        ensure!(
            same_complete_prefixes(&original.peers, &resumed.peers, height),
            "missing or changed certified peer history after release"
        );
        verify_released()?;
        require_retired(&self.root, header)?;
        eprintln!(
            "APS_RELEASE_REOPEN height={height} owner={} verified_prefixes={} cursor={height} pending=0 receipts=2 staged_locks=0",
            self.owner,
            resumed.peers.len()
        );
        // This checks an independent Core read after the process evidence is complete.
        // No stop, delay or queue outcome is counted as an allocation rejection.
        if let Some(genesis) = genesis {
            capacity_read::verify_recovered_history(
                &network.chain_id(),
                network.network_id(),
                &network.genesis().0,
                &genesis,
                &resumed.peers[self.owner].0,
            )?;
            require_retired(&self.root, header)?;
        }
        Ok(())
    }

    // Arm the listener before submission. A healthy dispatcher need not wait
    // for the test's independent finality queries against twelve processes.
    pub(super) fn listen(
        &self,
        case: &LiveCase<'_>,
        transaction: &SignedTransaction,
        height: u64,
        retry: bool,
    ) -> Result<Delivery> {
        if retry {
            return Ok(Delivery::Retry(Restart {
                owner: self.owner,
                probe: paid_push::Probe::start(
                    case.runtime,
                    Arc::clone(&self.listener),
                    self.root.clone(),
                    recipient()?,
                ),
            }));
        }
        self.listen_once(case, transaction, height, |_| Ok(()))
    }

    fn listen_once(
        &self,
        case: &LiveCase<'_>,
        transaction: &SignedTransaction,
        height: u64,
        check: impl FnOnce(&Value) -> Result<()> + Send + 'static,
    ) -> Result<Delivery> {
        let expected =
            notification::incoming(&recipient()?, transaction.hash_as_entrypoint(), height);
        let listener = Arc::clone(&self.listener);
        let root = self.root.clone();
        Ok(Delivery::Immediate(case.runtime.spawn(async move {
            let (mut stream, peer) =
                tokio::time::timeout(FINALITY_TIMEOUT, listener.accept()).await??;
            ensure!(peer.ip().is_loopback(), "nonlocal notification");
            tokio::time::timeout(Duration::from_secs(5), async {
                let body = notification::read_body(&mut stream).await?;
                ensure!(
                    body == expected,
                    "notification differs from the signed payment"
                );
                let cursor = before_success(&root, &body, height)?;
                check(&cursor)?;
                stream.write_all(notification::SUCCESS).await?;
                Ok::<_, eyre::Report>(cursor)
            })
            .await?
        })))
    }

    pub(super) fn verify(
        &self,
        case: &LiveCase<'_>,
        delivery: JoinHandle<Result<Value>>,
        decision: &CertifiedSettlement,
    ) -> Result<()> {
        let cursor = case.runtime.block_on(delivery)??;
        let header = &decision.block_header;
        ensure!(
            cursor == notification::cursor(header),
            "pre-acknowledgement cursor differs from the certified payment"
        );
        notification::wait_cursor(&self.root, header, Instant::now())?;
        // The full request has completed. Allow one request window to
        // publish retirement, without waiting through a retry backoff.
        let grace = Duration::from_millis(
            iroha_config::parameters::defaults::torii::PUSH_REQUEST_TIMEOUT_MS,
        );
        notification::wait_empty(&self.root, Instant::now() + grace)?;
        eprintln!(
            "APS_PAID_PUSH height={} before_ack=1 local_response=200 pending=0",
            header.height().get()
        );
        Ok(())
    }
}

// Sample immediately. An acknowledged queue must still exist, even while stopped.
fn require_retired(root: &Path, header: &BlockHeader) -> Result<()> {
    notification::wait_cursor(root, header, Instant::now())?;
    ensure!(
        initial_queue(root)? == InitialQueue::Empty,
        "acknowledged queue missing after release"
    );
    Ok(())
}

#[test]
fn retired_payment_requires_exact_cursor_and_existing_empty_queue() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let queue = root.join("queue");
    let cursor = root.join("applied-block-cursor.json");
    let header =
        |height, time| BlockHeader::new(NonZeroU64::new(height).unwrap(), None, None, time, 0);
    let release = header(4, 5_000);
    std::fs::create_dir(&queue)?;
    assert!(require_retired(root, &release).is_err());
    for other in [header(3, 4_000), header(4, 5_001), header(5, 6_000)] {
        std::fs::write(
            &cursor,
            norito::json::to_vec(&notification::cursor(&other))?,
        )?;
        assert!(require_retired(root, &release).is_err());
    }
    std::fs::write(
        &cursor,
        norito::json::to_vec(&notification::cursor(&release))?,
    )?;
    require_retired(root, &release)?;
    let job = queue.join("job.json");
    std::fs::write(&job, b"pending")?;
    assert!(require_retired(root, &release).is_err());
    std::fs::remove_file(job)?;
    require_retired(root, &release)?;
    std::fs::remove_dir(queue)?;
    assert!(require_retired(root, &release).is_err());
    Ok(())
}

/// Capture the durable cursor before the first success byte. The independently
/// verified block hash becomes available to the test after submission returns.
fn before_success(root: &Path, body: &Value, height: u64) -> Result<Value> {
    let mut queue = std::fs::read_dir(root.join("queue"))?;
    let first = queue
        .next()
        .transpose()?
        .ok_or_else(|| eyre!("missing pending payment"))?;
    ensure!(queue.next().is_none(), "duplicate pending payment");
    let job = notification::read_record(&first.path(), 16 * 1024)?;
    let payload = job
        .get("payload")
        .ok_or_else(|| eyre!("missing job payload"))?;
    let delivered = body
        .get("iroha")
        .ok_or_else(|| eyre!("missing payment notification"))?;
    ensure!(
        job.get("account_id") == delivered.get("account_id")
            && job.get("target_platform").and_then(Value::as_str) == Some("APNS")
            && job.get("attempts").and_then(Value::as_u64) == Some(0),
        "unexpected pending device or retry"
    );
    for key in ["account_id", "activity_kind", "tx_hash", "direction"] {
        ensure!(
            payload.get(key).is_some() && payload.get(key) == delivered.get(key),
            "pending job differs in {key}"
        );
    }
    ensure!(
        payload.get("block_height").and_then(Value::as_u64) == Some(height)
            && payload.get("instruction_index").and_then(Value::as_u64) == Some(0),
        "pending job height or instruction differs"
    );
    let cursor = notification::read_record(&root.join("applied-block-cursor.json"), 1024)?;
    ensure!(
        cursor.get("height").and_then(Value::as_u64) == Some(height),
        "push cursor does not cover the payment"
    );
    Ok(cursor)
}

#[test]
fn acknowledgement_observes_one_matching_queued_payment_and_its_cursor() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let queue = root.join("queue");
    std::fs::create_dir(&queue)?;
    let path = queue.join("job.json");
    let body = notification::incoming(
        &recipient()?,
        HashOf::<TransactionEntrypoint>::from_untyped_unchecked(hash(0xE2)),
        8,
    );
    let mut payment = body.get("iroha").unwrap().clone();
    payment
        .as_object_mut()
        .unwrap()
        .insert("block_height".to_owned(), Value::from(8_u64));
    payment
        .as_object_mut()
        .unwrap()
        .insert("instruction_index".to_owned(), Value::from(0_u64));
    let job = norito::json!({
        "account_id": (recipient()?.to_string()),
        "target_platform": "APNS",
        "attempts": 0,
        "payload": (payment)
    });
    let cursor = norito::json!({"version": 1, "height": 8, "block_hash": "certified"});
    let cursor_path = root.join("applied-block-cursor.json");
    std::fs::write(&cursor_path, norito::json::to_vec(&cursor)?)?;
    assert!(before_success(root, &body, 8).is_err());
    std::fs::write(&path, norito::json::to_vec(&job)?)?;
    assert_eq!(before_success(root, &body, 8)?, cursor);
    assert!(notification::wait_empty(root, Instant::now()).is_err());
    for key in ["account_id", "target_platform", "attempts"] {
        let mut wrong = job.clone();
        *wrong.get_mut(key).unwrap() = Value::from(1_u64);
        std::fs::write(&path, norito::json::to_vec(&wrong)?)?;
        assert!(before_success(root, &body, 8).is_err());
    }
    for key in [
        "account_id",
        "activity_kind",
        "tx_hash",
        "direction",
        "block_height",
        "instruction_index",
    ] {
        let mut wrong = job.clone();
        *wrong.get_mut("payload").unwrap().get_mut(key).unwrap() = Value::Null;
        std::fs::write(&path, norito::json::to_vec(&wrong)?)?;
        assert!(before_success(root, &body, 8).is_err());
    }
    std::fs::write(&path, norito::json::to_vec(&job)?)?;
    let extra = queue.join("duplicate.json");
    std::fs::copy(&path, &extra)?;
    assert!(before_success(root, &body, 8).is_err());
    std::fs::remove_file(extra)?;
    std::fs::write(
        &cursor_path,
        br#"{"version":1,"height":7,"block_hash":"old"}"#,
    )?;
    assert!(before_success(root, &body, 8).is_err());
    std::fs::remove_file(path)?;
    notification::wait_empty(root, Instant::now())
}

/// Authenticate each validator's own full prefix from its signed genesis. The
/// returned history starts at H2. Different local CommitQC bytes are permitted
/// across validators, but a restart must preserve each validator's own bytes.
#[derive(Clone, PartialEq, Eq)]
struct PeerPrefix(Vec<Vec<u8>>);

pub(super) struct DeadlineHistory(Vec<PeerPrefix>);

struct PaymentHistory {
    owner_tip: CertifiedBlock,
    peers: Vec<PeerPrefix>,
}

impl PaymentHistory {
    fn read(
        network: &Network,
        owner: usize,
        transaction: &SignedTransaction,
        decision: &CertifiedSettlement,
    ) -> Result<Self> {
        let mut owner_tip = None;
        let mut peers = Vec::new();
        for (index, peer) in network.all_peers().enumerate() {
            let mut history = authenticated_native_history(network, &peer.client())?;
            let local = certified_settlement(&history, *transaction.hash().as_ref())?
                .ok_or_else(|| eyre!("missing certified payment"))?;
            ensure!(local.same_decision(decision), "certified payment changed");
            verify_carrier(&local, transaction, decision.block_header.height().get())?;
            let mut wires = Vec::with_capacity(history.len());
            for block in &history {
                wires.push(block.block().encode_wire()?);
            }
            peers.push(PeerPrefix(wires));
            if index == owner {
                owner_tip = history.pop();
            }
        }
        let owner_tip = owner_tip.ok_or_else(|| eyre!("missing notification owner"))?;
        ensure!(
            owner_tip.block().header() == decision.block_header,
            "owner tip differs from the certified payment"
        );
        Ok(Self { owner_tip, peers })
    }
}

fn same_complete_prefixes(before: &[PeerPrefix], after: &[PeerPrefix], tip: u64) -> bool {
    let Ok(height) = usize::try_from(tip) else {
        return false;
    };
    height > 1
        && before.len() == 12
        && before == after
        && before
            .iter()
            .all(|peer| peer.0.len() == height - 1 && peer.0.iter().all(|wire| !wire.is_empty()))
}

impl Restart {
    pub(super) fn recover(
        mut self,
        case: &LiveCase<'_>,
        transaction: &SignedTransaction,
        decision: &CertifiedSettlement,
        observation: Option<&PrivateRegistration>,
        verify_live_registration: impl FnOnce() -> Result<()>,
    ) -> Result<DeadlineHistory> {
        let network = case.network;
        let rt = case.runtime;
        let original = PaymentHistory::read(network, self.owner, transaction, decision)?;
        let body =
            self.probe
                .observe(rt, &original.owner_tip, Instant::now() + FINALITY_TIMEOUT)?;
        if let Some(observation) = observation {
            ensure!(
                self.owner == observation.owner,
                "public retry moved to another validator"
            );
            // Observe the ordinary scheduled retry before stopping this process.
            // Otherwise the first retry could be entirely attributable to replay.
            let retry =
                self.probe
                    .observe(rt, &original.owner_tip, Instant::now() + FINALITY_TIMEOUT)?;
            ensure!(retry == body, "public retry changed the original request");
            observation.require_same_daemon(case)?;
            eprintln!(
                "APS_PUBLIC_RETRY owner={} pid={} height={} requests=2 local_response=503",
                self.owner,
                observation.pid,
                decision.block_header.height()
            );
        }
        let stopped = stop_peer_for_quorum_progress(network, rt, self.owner, 2)?;
        let pending = self.probe.stopped(&original.owner_tip, &body);
        // Restore the original process slot even if the durable observation failed.
        restart_quorum_progress_peer(network, rt, stopped)?;
        let pending = pending?;
        let recovered =
            wait_for_identical_settlement_finality(network, *transaction.hash().as_ref())?;
        ensure!(
            recovered.same_decision(decision),
            "restarted payment decision changed"
        );
        let resumed = PaymentHistory::read(network, self.owner, transaction, decision)?;
        let height = decision.block_header.height().get();
        ensure!(
            same_complete_prefixes(&original.peers, &resumed.peers, height),
            "missing or changed certified peer history across pending delivery restart"
        );
        verify_live_registration()?;
        // Only the persisted retry schedule can extend delivery waits. The
        // resumed daemon must record another 503 before a 200 is permitted.
        pending.retry_and_drain(&mut self.probe, rt, &resumed.owner_tip, &body)?;
        self.probe.finish(rt)?;
        eprintln!(
            "APS_PENDING_RESTART height={height} owner={} verified_prefixes={} live_registration=1 pending=0",
            self.owner,
            resumed.peers.len()
        );
        Ok(DeadlineHistory(resumed.peers))
    }
}

#[test]
fn pending_restart_requires_each_validators_own_complete_prefix() {
    let before = (0..12)
        .map(|i| PeerPrefix(vec![vec![i], vec![3]]))
        .collect::<Vec<_>>();
    assert!(same_complete_prefixes(&before, &before, 3));
    assert!(!same_complete_prefixes(&before, &before, u64::MAX));
    assert!(!same_complete_prefixes(&before, &before, 0));
    assert!(!same_complete_prefixes(&before, &before, 2));
    assert!(!same_complete_prefixes(&before[..11], &before[..11], 3));
    let mut changed = before.clone();
    changed.swap(4, 5);
    assert!(!same_complete_prefixes(&before, &changed, 3));
    for i in 0..12 {
        let mut lost = before.clone();
        lost[i].0.pop();
        assert!(!same_complete_prefixes(&lost, &lost, 3));
        let mut replaced = before.clone();
        replaced[i].0[1] = vec![4];
        assert!(!same_complete_prefixes(&before, &replaced, 3));
        let mut empty = before.clone();
        empty[i].0[0].clear();
        assert!(!same_complete_prefixes(&empty, &empty, 3));
    }
}
