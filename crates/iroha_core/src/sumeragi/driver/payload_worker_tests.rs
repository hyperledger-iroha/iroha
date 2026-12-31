//! Worker controls using actual signed authoring, coded rows and production file storage.
use crate::execution_attempt::ExecutionAttemptError as Attempt;
use crate::sumeragi::{
    bodies::{BodyLimits, FileBodyStore},
    body_read::{BodyReadError, BodyReadJob, BodyReadPoll, BodyReader},
    crypto::{BlsCrypto, KeyPairSigner},
    driver::{
        payload_worker::{PayloadWork, PayloadWorker},
        traits::{BlockStore, BodyStore},
    },
};
use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_crypto::{Algorithm, KeyPair, bls_normal_pop_prove};
use iroha_sumeragi::{
    api::Event,
    availability::{AvailabilitySource, AvailableBody},
    crypto::Signer,
    message::{PayloadChunk, Qc, SyncEntry, WireMessage},
    types::Hash32,
};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
#[derive(Default)]
pub(super) struct ObservedProgress {
    pub(super) events: Vec<Event>,
    pub(super) sends: Vec<(Vec<iroha_sumeragi::types::PublicKey>, WireMessage)>,
    pub(super) retry: bool,
    pub(super) refused: bool,
}
#[derive(Default)]
struct Capture(std::sync::Mutex<Vec<(iroha_sumeragi::types::PublicKey, super::traits::Frame)>>);
impl super::traits::Net for Capture {
    fn send(
        &self,
        peer: &iroha_sumeragi::types::PublicKey,
        frame: &super::traits::Frame,
    ) -> super::traits::SendOutcome {
        self.0.lock().unwrap().push((peer.clone(), frame.clone()));
        super::traits::SendOutcome::Admitted
    }
}
pub(super) struct Blocks {
    source: AvailabilitySource,
    unavailable: AtomicBool,
    /// Report that every committed body must be decoded from storage.
    evicted: AtomicBool,
    calls: AtomicUsize,
    stored: Option<FileBodyStore>,
    budget: AllocationBudget,
    pending: std::sync::Mutex<Option<super::acquisition::StoredAcquisition>>,
    pub(super) first: u64,
}
struct Absent(AvailabilitySource);
impl BodyReadJob for Absent {
    fn source(&self) -> &AvailabilitySource {
        &self.0
    }
    fn poll(&mut self, _: &AllocationBudget) -> Result<BodyReadPoll, BodyReadError> {
        Ok(BodyReadPoll::Absent)
    }
}
impl BodyReader for Blocks {
    fn begin_read(&self, s: AvailabilitySource) -> Result<Box<dyn BodyReadJob>, BodyReadError> {
        if let Some(stored) = &self.stored {
            assert_eq!(
                s, self.source,
                "retry must preserve exact independent authority"
            );
            return stored.begin_read(s);
        }
        Ok(Box::new(Absent(s)))
    }
}
impl BlockStore for Blocks {
    fn retired_publication(
        self: std::sync::Arc<Self>,
    ) -> Option<std::sync::Arc<dyn crate::sumeragi::driver::traits::RetiredPublication>> {
        None
    }
    fn lane_cut_tip(&self) -> Option<crate::sumeragi::lanes::original::LaneCutTip> {
        None
    }
    fn committed_body(
        &self,
        height: u64,
    ) -> Result<Option<(AvailableBody, Qc)>, Attempt<io::Error>> {
        use super::acquisition::{StoredAcquisition, StoredProgress};
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(io::Error::from(io::ErrorKind::WouldBlock).into());
        }
        let Some(stored) = &self.stored else {
            return Ok(None);
        };
        assert_eq!(height, self.source.height());
        let mut pending = self.pending.lock().unwrap();
        if pending.is_none() {
            *pending = Some(
                StoredAcquisition::begin(stored, self.source.clone())
                    .map_err(|error| io::Error::other(format!("{error:?}")))?,
            );
        }
        match pending
            .as_mut()
            .unwrap()
            .poll(&self.budget, &BlsCrypto::new())
        {
            Ok(StoredProgress::Available(body)) => {
                *pending = None;
                let mut qc = super::tests::commit_qc(&body, Hash32::ZERO);
                qc.block_hash = body.source().block_hash();
                Ok(Some((body, qc)))
            }
            Ok(StoredProgress::Absent) => {
                *pending = None;
                Ok(None)
            }
            Ok(StoredProgress::Pending(_)) => {
                Err(io::Error::from(io::ErrorKind::WouldBlock).into())
            }
            Err(error) => Err(io::Error::other(format!("{error:?}")).into()),
        }
    }
    fn body_is_in_memory(&self, _: u64) -> bool {
        !self.evicted.load(Ordering::SeqCst)
    }
    fn height(&self) -> u64 {
        0
    }
    fn first_servable_height(&self) -> u64 {
        self.first
    }
    fn entry(&self, _: u64) -> Result<Option<SyncEntry>, Attempt<io::Error>> {
        Ok(None)
    }
    fn availability_source(
        &self,
        h: u64,
        hash: Hash32,
    ) -> Result<Option<AvailabilitySource>, Attempt<io::Error>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(io::Error::from(io::ErrorKind::WouldBlock).into());
        }
        Ok(Some(
            AvailabilitySource::new(
                self.source.instance(),
                h,
                hash,
                self.source.config().clone(),
            )
            .unwrap(),
        ))
    }
    fn append(&self, _: &AvailableBody, _: &Qc) -> Result<(), Attempt<io::Error>> {
        unreachable!()
    }
}
pub(super) struct Fixture {
    pub(super) body: AvailableBody,
    pub(super) source: AvailabilitySource,
    pub(super) budget: AllocationBudget,
    crypto: Arc<BlsCrypto>,
    pub(super) signers: Vec<Arc<dyn Signer>>,
    pub(super) blocks: Blocks,
    pub(super) bodies: FileBodyStore,
    directory: tempfile::TempDir,
}
impl Fixture {
    pub(super) fn new() -> Self {
        Self::with_payload_size(2049)
    }

    pub(super) fn with_payload_size(size: usize) -> Self {
        let (body, source, budget) = crate::sumeragi::body_record::tests::fixture(size);
        let crypto = Arc::new(BlsCrypto::new());
        let mut signers: Vec<Arc<dyn Signer>> = (1..=4)
            .map(|seed| -> Arc<dyn Signer> {
                let pair = KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal);
                crypto
                    .admit(
                        pair.public_key(),
                        &bls_normal_pop_prove(pair.private_key()).unwrap(),
                    )
                    .unwrap();
                Arc::new(KeyPairSigner::new(&pair).unwrap())
            })
            .collect();
        signers.sort_by(|a, b| a.public_key().cmp(b.public_key()));
        let dir = tempfile::tempdir().unwrap();
        let bodies = FileBodyStore::open(
            dir.path(),
            &source.instance(),
            crypto.clone(),
            BodyLimits::default(),
            budget.clone(),
        )
        .unwrap();
        let blocks = Blocks {
            source: source.clone(),
            unavailable: AtomicBool::new(false),
            evicted: AtomicBool::new(false),
            calls: AtomicUsize::new(0),
            stored: None,
            budget: budget.clone(),
            pending: std::sync::Mutex::new(None),
            first: 1,
        };
        Self {
            body,
            source,
            budget,
            crypto,
            signers,
            blocks,
            bodies,
            directory: dir,
        }
    }
    pub(super) fn worker(&self) -> PayloadWorker {
        PayloadWorker::new(
            self.source.instance(),
            self.budget.clone(),
            self.crypto.clone(),
            vec![self.signers[0].clone()],
            4,
            0,
        )
    }
    fn install_committed_body(&mut self) {
        let committed = FileBodyStore::open(
            &self.directory.path().join("committed"),
            &self.source.instance(),
            self.crypto.clone(),
            BodyLimits::default(),
            self.budget.clone(),
        )
        .unwrap();
        committed
            .put(&self.source.block_hash(), &self.body)
            .unwrap();
        self.blocks.stored = Some(committed);
    }
    pub(super) fn poll(&self, w: &mut PayloadWorker, work: PayloadWork) -> ObservedProgress {
        let net = Capture::default();
        let result = super::serve::serve(
            super::serve::ServeRequest::Payload(Box::new(work)),
            self.source.instance(),
            &self.bodies,
            &self.blocks,
            &net,
            w,
        )
        .unwrap();
        let sends = net
            .0
            .into_inner()
            .unwrap()
            .into_iter()
            .map(|(peer, frame)| {
                let mut message = WireMessage::decode(&frame.bytes, usize::MAX).unwrap();
                message.admit_owned_bytes(&self.budget).unwrap();
                (vec![peer], message)
            })
            .collect();
        ObservedProgress {
            events: result.events,
            sends,
            retry: result.retry,
            refused: result.refused,
        }
    }
    pub(super) fn drain(&self, w: &mut PayloadWorker, mut p: ObservedProgress) -> ObservedProgress {
        let mut all = ObservedProgress::default();
        for _ in 0..4096 {
            all.events.append(&mut p.events);
            all.sends.append(&mut p.sends);
            if !p.retry {
                return all;
            }
            p = self.poll(w, PayloadWork::Poll);
        }
        panic!("worker did not quiesce");
    }
    pub(super) fn disseminate(&self) -> PayloadWork {
        PayloadWork::Disseminate {
            peers: vec![self.signers[1].public_key().clone()],
            body: self.body.clone(),
        }
    }
}
#[test]
fn original_rows_reconstruct_through_worker_and_waiting_does_not_spin() {
    let f = Fixture::new();
    let mut sender = f.worker();
    let p = f.poll(&mut sender, f.disseminate());
    let sent = f.drain(&mut sender, p);
    let mut receiver = f.worker();
    let mut messages = sent.sends.into_iter().map(|(_, m)| m);
    let WireMessage::PayloadManifest(manifest) = messages.next().unwrap() else {
        panic!()
    };
    let p = f.poll(
        &mut receiver,
        PayloadWork::Acquire {
            source: f.source.clone(),
            manifest: manifest.clone(),
        },
    );
    assert!(p.events.is_empty());
    assert!(!p.retry, "a manifest without rows waits for actual ingress");
    let mut available = Vec::new();
    for msg in messages {
        if let WireMessage::PayloadChunk(chunk) = msg {
            let p = f.poll(
                &mut receiver,
                PayloadWork::Chunk {
                    from: f.signers[0].public_key().clone(),
                    chunk,
                },
            );
            available.extend(p.events);
        }
    }
    assert!(matches!(available.as_slice(),[Event::BodyAvailable{block}] if block==&f.body));
}

#[test]
fn multistripe_dissemination_reaches_rank_before_parity_and_repairs_bursts() {
    let f = Fixture::with_payload_size((1 << 20) + 1);
    let mut sender = f.worker();
    let first = f.poll(&mut sender, f.disseminate());
    let frames = f.drain(&mut sender, first);
    let mut messages = frames.sends.into_iter().map(|(_, msg)| msg);
    let WireMessage::PayloadManifest(manifest) = messages.next().unwrap() else {
        panic!("manifest precedes all signed rows")
    };
    let rows: Vec<_> = messages
        .map(|msg| match msg {
            WireMessage::PayloadChunk(row) => row,
            _ => panic!("expected signed row"),
        })
        .collect();
    assert_eq!(
        rows.iter().map(|row| row.index).collect::<Vec<_>>(),
        [0, 6, 1, 7, 2, 8, 3, 9, 4, 10, 5, 11]
    );
    // Missing send ordinal 1 drops signed index 6. Each four-row burst
    // erases two rows per stripe, including across the data/parity boundary.
    for (lost, completes_at) in [(0..0, 9), (1..2, 10), (0..4, 11), (6..10, 11), (8..12, 9)] {
        let mut receiver = f.worker();
        f.poll(
            &mut receiver,
            PayloadWork::Acquire {
                source: f.source.clone(),
                manifest: manifest.clone(),
            },
        );
        let mut completed = Vec::new();
        for (ordinal, row) in rows.iter().enumerate() {
            if lost.contains(&ordinal) {
                continue;
            }
            let p = f.poll(
                &mut receiver,
                PayloadWork::Chunk {
                    from: f.signers[0].public_key().clone(),
                    chunk: row.clone(),
                },
            );
            for event in p.events {
                assert!(matches!(event, Event::BodyAvailable { block } if block == f.body));
                completed.push(row.index);
            }
        }
        assert_eq!(completed, [completes_at]);
    }
}

#[test]
fn rebroadcast_reuses_retained_codeword_and_original_signatures() {
    let f = Fixture::new();
    let mut w = f.worker();
    let p = f.poll(&mut w, f.disseminate());
    let first = f.drain(&mut w, p);
    let calls = f.blocks.calls.load(Ordering::SeqCst);
    let held = f.budget.reserved_bytes();
    let p = f.poll(&mut w, f.disseminate());
    let second = f.drain(&mut w, p);
    assert_eq!(first.sends, second.sends);
    assert_eq!(
        calls,
        f.blocks.calls.load(Ordering::SeqCst),
        "no second authority lookup/encoding job"
    );
    drop(first);
    drop(second);
    assert!(
        f.budget.reserved_bytes() < held,
        "only outgoing row handles were released; cache remains"
    );
    let before = f.budget.reserved_bytes();
    f.poll(&mut w, PayloadWork::Applied(1));
    assert!(
        f.budget.reserved_bytes() < before,
        "completed-height codeword released"
    );
}
#[test]
fn source_refusal_retains_exact_historical_serve_request() {
    let f = Fixture::new();
    f.bodies.put(&f.source.block_hash(), &f.body).unwrap();
    let mut w = f.worker();
    f.blocks.unavailable.store(true, Ordering::SeqCst);
    let p = f.poll(
        &mut w,
        PayloadWork::Serve {
            to: f.signers[1].public_key().clone(),
            height: f.source.height(),
            block_hash: f.source.block_hash(),
        },
    );
    assert!(p.retry && p.sends.is_empty() && p.events.is_empty());
    f.blocks.unavailable.store(false, Ordering::SeqCst);
    let p = f.poll(&mut w, PayloadWork::Poll);
    let all = f.drain(&mut w, p);
    assert!(
        matches!(&all.sends[0].1,WireMessage::PayloadManifest(m) if m.availability==*f.body.availability())
    );
}
#[test]
fn resource_refusal_preserves_author_and_never_becomes_empty_work() {
    let f = Fixture::new();
    let mut w = f.worker();
    let mut header = f.body.header().clone();
    header.availability_digest = Hash32::ZERO;
    let hold = ChargedBuffer::<u8>::new((1 << 25) - f.budget.reserved_bytes(), &f.budget).unwrap();
    let p = f.poll(
        &mut w,
        PayloadWork::Author {
            req: 19,
            config: f.source.config().clone(),
            header,
            payload: f.body.payload().clone(),
        },
    );
    assert!(p.retry && p.refused && p.events.is_empty());
    drop(hold);
    let p = f.poll(&mut w, PayloadWork::Poll);
    assert!(matches!(p.events.as_slice(),[Event::PayloadAuthored{req:19,body}] if body==&f.body));
    let p = f.poll(&mut w, f.disseminate());
    let sent = f.drain(&mut w, p);
    assert!(!sent.sends.is_empty());
    assert_eq!(
        f.blocks.calls.load(Ordering::SeqCst),
        0,
        "author retained original codeword and authority"
    );
}
#[test]
fn stored_fetch_verifies_actual_file_then_returns_custody_without_remote_request() {
    let f = Fixture::new();
    f.bodies.put(&f.source.block_hash(), &f.body).unwrap();
    let mut w = f.worker();
    let p = f.poll(
        &mut w,
        PayloadWork::Fetch {
            source: f.source.clone(),
            peers: vec![f.signers[1].public_key().clone()],
        },
    );
    let all = f.drain(&mut w, p);
    assert!(all.sends.is_empty());
    assert!(matches!(all.events.as_slice(),[Event::BodyAvailable{block}] if block==&f.body));
}

/// Hold the original file read on its allocation pool while persistence retires its path.
fn pending_stored_fetch(f: &Fixture) -> PayloadWorker {
    f.bodies.put(&f.source.block_hash(), &f.body).unwrap();
    let mut worker = f.worker();
    f.budget.set_limit_bytes(f.budget.reserved_bytes());
    let pending = f.poll(
        &mut worker,
        PayloadWork::Fetch {
            source: f.source.clone(),
            peers: vec![f.signers[1].public_key().clone()],
        },
    );
    assert!(pending.retry && pending.refused);
    assert!(pending.events.is_empty() && pending.sends.is_empty());
    worker
}

#[test]
fn applied_body_pruned_during_read_reacquires_exact_committed_custody() {
    let mut f = Fixture::new();
    f.install_committed_body();
    let mut worker = pending_stored_fetch(&f);
    f.bodies.prune_through(f.source.height()).unwrap();
    f.budget.set_limit_bytes(1 << 25);
    let progress = f.poll(&mut worker, PayloadWork::Poll);
    assert!(
        progress.events.is_empty(),
        "pruning cannot itself grant custody"
    );
    let complete = f.drain(&mut worker, progress);
    assert!(
        complete.sends.is_empty(),
        "no remote recovery masks the local race"
    );
    assert!(
        matches!(complete.events.as_slice(), [Event::BodyAvailable { block }] if block == &f.body)
    );
}

#[test]
fn a_request_below_the_retained_history_is_not_looked_up() {
    let mut f = Fixture::new();
    f.bodies.put(&f.source.block_hash(), &f.body).unwrap();
    f.blocks.first = f.source.height() + 1;
    let mut w = f.worker();
    let request = || PayloadWork::Serve {
        to: f.signers[1].public_key().clone(),
        height: f.source.height(),
        block_hash: f.source.block_hash(),
    };
    let below = f.poll(&mut w, request());
    assert!(!below.retry && below.sends.is_empty() && below.events.is_empty());
    assert_eq!(f.blocks.calls.load(Ordering::SeqCst), 0);
    f.blocks.first = f.source.height();
    let retained = f.poll(&mut w, request());
    let all = f.drain(&mut w, retained);
    assert!(matches!(&all.sends[0].1, WireMessage::PayloadManifest(_)));
}

#[test]
fn unknown_committed_hash_cancels_only_that_lookup_and_valid_serving_continues() {
    let mut f = Fixture::new();
    f.install_committed_body();
    let mut worker = f.worker();
    let stale = f.poll(
        &mut worker,
        PayloadWork::Serve {
            to: f.signers[1].public_key().clone(),
            height: f.source.height(),
            block_hash: Hash32([0x91; 32]),
        },
    );
    let stale = f.drain(&mut worker, stale);
    assert!(stale.events.is_empty() && stale.sends.is_empty());
    let valid = f.poll(
        &mut worker,
        PayloadWork::Serve {
            to: f.signers[1].public_key().clone(),
            height: f.source.height(),
            block_hash: f.source.block_hash(),
        },
    );
    let valid = f.drain(&mut worker, valid);
    assert!(
        matches!(&valid.sends[0].1, WireMessage::PayloadManifest(manifest)
        if manifest.header == *f.body.header() && manifest.availability == *f.body.availability())
    );
}

/// The second signer asks for `block_hash` at the committed height.
fn ask(f: &Fixture, block_hash: Hash32) -> PayloadWork {
    PayloadWork::Serve {
        to: f.signers[1].public_key().clone(),
        height: f.source.height(),
        block_hash,
    }
}

/// Run one turn, and return whether more work waits and what the second signer pays.
fn charge(
    f: &Fixture,
    worker: &mut PayloadWorker,
    net: &Capture,
    work: PayloadWork,
) -> (bool, u64) {
    let progress = worker.step(work, &f.bodies, &f.blocks, net).unwrap();
    let peer = f.signers[1].public_key();
    assert!(progress.charges.iter().all(|(charged, _)| charged == peer));
    let bytes = progress.charges.iter().map(|(_, bytes)| *bytes).sum();
    (progress.retry, bytes)
}

fn frame_bytes(net: &Capture) -> u64 {
    let frames = net.0.lock().unwrap();
    frames
        .iter()
        .map(|(_, frame)| frame.bytes.len() as u64)
        .sum()
}

/// Serve the committed body until its first frame, the signed manifest, was sent.
fn serve_manifest(f: &Fixture, worker: &mut PayloadWorker, net: &Capture) {
    let mut charged = charge(f, worker, net, ask(f, f.source.block_hash())).1;
    while net.0.lock().unwrap().is_empty() {
        let (more, bytes) = charge(f, worker, net, PayloadWork::Poll);
        assert!(more, "the response starts");
        charged += bytes;
    }
    assert_eq!(charged, frame_bytes(net));
}

#[test]
fn a_replaced_response_costs_the_unsent_part_of_a_body_from_storage() {
    let mut f = Fixture::with_payload_size(64 * 1024);
    f.install_committed_body();
    f.blocks.evicted.store(true, Ordering::SeqCst);
    let length = u64::from(f.body.header().payload_len);
    let net = Capture::default();
    let mut worker = f.worker();
    serve_manifest(&f, &mut worker, &net);

    // The same request again keeps the response and sends its next frame.
    let before = frame_bytes(&net);
    let (_, bytes) = charge(&f, &mut worker, &net, ask(&f, f.source.block_hash()));
    let sent = frame_bytes(&net);
    assert!(before < sent && sent < length);
    assert_eq!(bytes, sent - before);

    // Another request ends it, and the peer has then paid for the whole body.
    let other = Hash32([0x91; 32]);
    let (more, bytes) = charge(&f, &mut worker, &net, ask(&f, other));
    assert!(more);
    assert_eq!(bytes, length - sent);
    // Nobody holds the block it names, but looking costs a decode of the committed one.
    let (more, bytes) = charge(&f, &mut worker, &net, PayloadWork::Poll);
    assert_eq!((more, bytes), (false, length));
    assert_eq!(frame_bytes(&net), sent);
}

#[test]
fn a_replaced_response_costs_nothing_more_without_a_decode() {
    let other = Hash32([0x91; 32]);
    for from_body_store in [false, true] {
        let mut f = Fixture::with_payload_size(64 * 1024);
        if from_body_store {
            // This store verifies a file and decodes no block, whatever Kura holds.
            f.bodies.put(&f.source.block_hash(), &f.body).unwrap();
            f.blocks.evicted.store(true, Ordering::SeqCst);
        } else {
            f.install_committed_body();
        }
        let net = Capture::default();
        let mut worker = f.worker();
        serve_manifest(&f, &mut worker, &net);
        let sent = frame_bytes(&net);
        let mut turn = charge(&f, &mut worker, &net, ask(&f, other));
        assert_eq!(turn.1, 0);
        while turn.0 {
            turn = charge(&f, &mut worker, &net, PayloadWork::Poll);
            assert_eq!(turn.1, 0);
        }
        assert_eq!(frame_bytes(&net), sent);
    }
}

#[test]
fn a_complete_response_from_storage_costs_its_frames() {
    let mut f = Fixture::with_payload_size(64 * 1024);
    f.install_committed_body();
    f.blocks.evicted.store(true, Ordering::SeqCst);
    let net = Capture::default();
    let mut worker = f.worker();
    let mut turn = charge(&f, &mut worker, &net, ask(&f, f.source.block_hash()));
    let mut charged = turn.1;
    while turn.0 {
        turn = charge(&f, &mut worker, &net, PayloadWork::Poll);
        charged += turn.1;
    }
    assert!(charged > u64::from(f.body.header().payload_len));
    assert_eq!(charged, frame_bytes(&net));
    // The next request follows a finished response and abandons nothing.
    let (_, bytes) = charge(&f, &mut worker, &net, ask(&f, Hash32([0x91; 32])));
    assert_eq!(bytes, 0);
}

/// One stripe of six rows, with the body in the store that serves an unapplied height.
fn streamed() -> Fixture {
    let f = Fixture::with_payload_size(64 * 1024);
    f.bodies.put(&f.source.block_hash(), &f.body).unwrap();
    f
}

/// The validator at `index` asks for the block of the fixture.
fn want(f: &Fixture, index: usize) -> PayloadWork {
    PayloadWork::Serve {
        to: f.signers[index].public_key().clone(),
        height: f.source.height(),
        block_hash: f.source.block_hash(),
    }
}

/// The rows sent to the validator at `index`, in the order of sending.
fn rows_to<'a>(f: &Fixture, sent: &'a ObservedProgress, index: usize) -> Vec<&'a PayloadChunk> {
    let to = std::slice::from_ref(f.signers[index].public_key());
    sent.sends
        .iter()
        .filter(|(peers, _)| peers.as_slice() == to)
        .filter_map(|(_, message)| match message {
            WireMessage::PayloadChunk(row) => Some(row),
            _ => None,
        })
        .collect()
}

/// What a new validator reports when it receives these messages of the author.
fn received(f: &Fixture, messages: impl IntoIterator<Item = WireMessage>) -> Vec<Event> {
    let mut receiver = f.worker();
    let mut events = Vec::new();
    for message in messages {
        let work = match message {
            WireMessage::PayloadManifest(manifest) => PayloadWork::Acquire {
                source: f.source.clone(),
                manifest,
            },
            WireMessage::PayloadChunk(chunk) => PayloadWork::Chunk {
                from: f.signers[0].public_key().clone(),
                chunk,
            },
            _ => panic!("unexpected availability output"),
        };
        events.extend(f.poll(&mut receiver, work).events);
    }
    events
}

#[test]
fn the_author_sends_each_row_once_to_a_validator_that_asks_early_or_late() {
    let f = streamed();
    let mut worker = f.worker();
    let peers = (1..4)
        .map(|index| f.signers[index].public_key().clone())
        .collect();
    let mut sent = f.poll(
        &mut worker,
        PayloadWork::Disseminate {
            peers,
            body: f.body.clone(),
        },
    );
    // Two validators ask while their rows are on the way, and one after its last row.
    for index in 1..4 {
        if index == 3 {
            sent = f.drain(&mut worker, sent);
        }
        let turn = f.poll(&mut worker, want(&f, index));
        sent.sends.extend(turn.sends);
        sent.retry = turn.retry;
    }
    let sent = f.drain(&mut worker, sent);
    for index in 1..4 {
        let rows: Vec<_> = rows_to(&f, &sent, index)
            .iter()
            .map(|row| row.index)
            .collect();
        assert_eq!(
            rows,
            [0, 1, 2, 3, 4, 5],
            "each row must reach each validator once"
        );
    }
    assert_eq!(sent.sends.len(), 3 * 7);
    assert_eq!(
        f.blocks.calls.load(Ordering::SeqCst),
        0,
        "the author must not read its block again"
    );
}

#[test]
fn a_second_request_repairs_lost_rows_during_and_after_the_stream() {
    for ended in [false, true] {
        let f = streamed();
        let mut worker = f.worker();
        let mut sent = f.poll(&mut worker, f.disseminate());
        if ended {
            sent = f.drain(&mut worker, sent);
        }
        for _ in 0..2 {
            let turn = f.poll(&mut worker, want(&f, 1));
            sent.sends.extend(turn.sends);
            sent.retry = turn.retry;
        }
        let sent = f.drain(&mut worker, sent);
        assert_eq!(
            rows_to(&f, &sent, 1).len(),
            12,
            "a second request must bring every row again"
        );
        // Three lost rows leave three, and a stripe needs four.
        let mut lost = 3;
        let arrived = sent.sends.into_iter().map(|(_, message)| message);
        let arrived = arrived.filter(|message| match message {
            WireMessage::PayloadChunk(row) if row.index < 3 && lost > 0 => {
                lost -= 1;
                false
            }
            _ => true,
        });
        let events = received(&f, arrived);
        assert!(matches!(events.as_slice(), [Event::BodyAvailable { block }] if block == &f.body));
    }
}

#[test]
fn a_repeated_proposal_does_not_renew_the_first_request() {
    let f = streamed();
    let mut worker = f.worker();
    let peers = (1..4)
        .map(|index| f.signers[index].public_key().clone())
        .collect();
    let mut sent = f.poll(
        &mut worker,
        PayloadWork::Disseminate {
            peers,
            body: f.body.clone(),
        },
    );
    // Another recipient list opens a second stream, which is ahead of the first one when the
    // validator asks again.
    for work in [want(&f, 1), f.disseminate(), want(&f, 1)] {
        let turn = f.poll(&mut worker, work);
        sent.sends.extend(turn.sends);
        sent.retry = turn.retry;
    }
    let sent = f.drain(&mut worker, sent);
    assert_eq!(
        rows_to(&f, &sent, 1).len(),
        3 * 6,
        "a second stream must not leave another request unanswered"
    );
}

#[test]
fn a_first_request_is_served_when_the_author_stopped_after_some_rows() {
    for restarted in [false, true] {
        let f = streamed();
        let mut worker = f.worker();
        let mut sent = f.poll(&mut worker, f.disseminate());
        for _ in 0..2 {
            let turn = f.poll(&mut worker, PayloadWork::Poll);
            sent.sends.extend(turn.sends);
        }
        assert_eq!(rows_to(&f, &sent, 1).len(), 2);
        if restarted {
            worker = f.worker();
        } else {
            let applied = f.poll(&mut worker, PayloadWork::Applied(f.source.height()));
            assert!(!applied.retry && applied.sends.is_empty());
        }
        let turn = f.poll(&mut worker, want(&f, 1));
        sent.sends.extend(f.drain(&mut worker, turn).sends);
        assert_eq!(rows_to(&f, &sent, 1).len(), 2 + 6);
        let events = received(&f, sent.sends.into_iter().map(|(_, message)| message));
        assert!(matches!(events.as_slice(), [Event::BodyAvailable { block }] if block == &f.body));
    }
}

#[test]
fn a_first_request_is_served_for_a_block_of_another_author() {
    let f = streamed();
    let mut worker = PayloadWorker::new(
        f.source.instance(),
        f.budget.clone(),
        f.crypto.clone(),
        vec![f.signers[1].clone()],
        4,
        0,
    );
    let mut sent = f.poll(
        &mut worker,
        PayloadWork::Disseminate {
            peers: vec![f.signers[2].public_key().clone()],
            body: f.body.clone(),
        },
    );
    let turn = f.poll(&mut worker, want(&f, 2));
    sent.sends.extend(turn.sends);
    sent.retry = turn.retry;
    let sent = f.drain(&mut worker, sent);
    assert_eq!(rows_to(&f, &sent, 2).len(), 12);
}

#[test]
fn committed_lookup_keeps_exact_original_read_on_resource_refusal() {
    let mut f = Fixture::new();
    f.install_committed_body();
    let mut worker = f.worker();
    f.budget.set_limit_bytes(f.budget.reserved_bytes());
    f.poll(
        &mut worker,
        PayloadWork::Fetch {
            source: f.source.clone(),
            peers: vec![f.signers[1].public_key().clone()],
        },
    );
    let pending = f.poll(&mut worker, PayloadWork::Poll);
    assert!(pending.retry && pending.refused && pending.events.is_empty());
    {
        let held = f.blocks.pending.lock().unwrap();
        assert_eq!(held.as_ref().unwrap().source(), &f.source);
    }
    f.budget.set_limit_bytes(1 << 25);
    let progress = f.poll(&mut worker, PayloadWork::Poll);
    let complete = f.drain(&mut worker, progress);
    assert!(
        matches!(complete.events.as_slice(), [Event::BodyAvailable { block }] if block == &f.body)
    );
    assert!(f.blocks.pending.lock().unwrap().is_none());
    assert!(complete.sends.is_empty());
}

#[test]
fn committed_corruption_is_never_a_stale_lookup_or_remote_fetch() {
    let mut f = Fixture::new();
    f.install_committed_body();
    let committed = f.blocks.stored.as_ref().unwrap();
    std::fs::write(
        committed.body_path(f.source.height(), &f.source.block_hash()),
        b"corrupt",
    )
    .unwrap();
    let mut worker = f.worker();
    f.poll(
        &mut worker,
        PayloadWork::Serve {
            to: f.signers[1].public_key().clone(),
            height: f.source.height(),
            block_hash: Hash32([0x91; 32]),
        },
    );
    let capture = Capture::default();
    assert!(
        worker
            .step(PayloadWork::Poll, &f.bodies, &f.blocks, &capture)
            .is_err()
    );
    assert!(capture.0.lock().unwrap().is_empty());
}

// Hold two independent descriptors between admission and completion. Serve runs first,
// then Fetch goes to the front of the queue. Neither can allocate the physical read.
fn pending_release_reads(f: &Fixture) -> PayloadWorker {
    f.bodies.put(&f.source.block_hash(), &f.body).unwrap();
    let mut worker = f.worker();
    f.budget.set_limit_bytes(f.budget.reserved_bytes());
    for work in [
        PayloadWork::Serve {
            to: f.signers[1].public_key().clone(),
            height: f.source.height(),
            block_hash: f.source.block_hash(),
        },
        PayloadWork::Fetch {
            source: f.source.clone(),
            peers: vec![f.signers[2].public_key().clone()],
        },
    ] {
        let pending = f.poll(&mut worker, work);
        assert!(pending.retry && pending.refused);
        assert!(pending.events.is_empty() && pending.sends.is_empty());
    }
    worker
}

#[test]
fn lock_superseded_release_preserves_pending_serve_and_fetch() {
    for committed in [false, true] {
        let mut f = Fixture::new();
        if committed {
            f.install_committed_body();
        }
        let limit = f.budget.limit_bytes();
        let mut worker = pending_release_reads(&f);
        let height = f.source.height();
        let hash = f.source.block_hash();
        let path = f.bodies.body_path(height, &hash);
        assert!(path.is_file());
        f.bodies.release(height, &[hash]).unwrap();
        assert!(!f.bodies.retirement_authorized(height));
        f.budget.set_limit_bytes(limit);

        let capture = Capture::default();
        let Ok(first) = worker.step(PayloadWork::Poll, &f.bodies, &f.blocks, &capture) else {
            panic!("a lock-superseded body must not stop the availability worker");
        };
        assert!(first.retry && first.events.is_empty());
        assert!(capture.0.lock().unwrap().is_empty());
        let next = f.poll(&mut worker, PayloadWork::Poll);
        let all = f.drain(&mut worker, next);
        // Windows can keep deletion pending until both descriptors close.
        assert!(path.parent().unwrap().is_dir() && !path.try_exists().unwrap());
        if committed {
            assert!(matches!(
                all.events.as_slice(),
                [Event::BodyAvailable { block }] if block == &f.body
            ));
            // Serve must send exactly the original manifest and signed rows to its peer.
            let mut reference = f.worker();
            let sent = f.poll(&mut reference, f.disseminate());
            let expected = f.drain(&mut reference, sent);
            assert!(!expected.sends.is_empty());
            assert_eq!(all.sends, expected.sends);
        } else {
            // No local custody remains. Only Fetch may ask its peer for this exact hash.
            assert!(all.events.is_empty());
            assert!(matches!(
                all.sends.as_slice(),
                [(peers, WireMessage::PayloadRequest(request))]
                    if peers.as_slice() == std::slice::from_ref(f.signers[2].public_key())
                        && request.instance == f.source.instance()
                        && request.height == height
                        && request.block_hash == hash
            ));
        }
    }
}

#[test]
fn release_does_not_authorize_loss_of_a_republished_body() {
    for (replace, release_other) in [(false, false), (true, false), (false, true)] {
        let f = Fixture::new();
        let height = f.source.height();
        let hash = f.source.block_hash();
        let mut other = hash;
        other.0[0] ^= 1;
        let limit = f.budget.limit_bytes();
        f.bodies.put(&hash, &f.body).unwrap();
        f.bodies.release(height, &[hash]).unwrap();
        // A new publication must not inherit the release. Neither a different
        // name for its inode nor a different inode at its name matches the read.
        let mut worker = pending_stored_fetch(&f);
        let path = f.bodies.body_path(height, &hash);
        let moved = f.bodies.body_path(height, &other);
        std::fs::rename(&path, &moved).unwrap();
        if replace {
            std::fs::copy(&moved, &path).unwrap();
        }
        let removed = if release_other { other } else { hash };
        f.bodies.release(height, &[removed]).unwrap();
        f.budget.set_limit_bytes(limit);
        let capture = Capture::default();
        assert!(
            worker
                .step(PayloadWork::Poll, &f.bodies, &f.blocks, &capture)
                .is_err(),
            "a previous release cannot authorize a later disappearance or replacement"
        );
        assert!(capture.0.lock().unwrap().is_empty());
    }
}

#[test]
fn disappearance_without_local_retirement_remains_a_storage_fault() {
    let f = Fixture::new();
    let mut worker = pending_stored_fetch(&f);
    std::fs::remove_file(
        f.bodies
            .body_path(f.source.height(), &f.source.block_hash()),
    )
    .unwrap();
    f.budget.set_limit_bytes(1 << 25);
    assert!(
        worker
            .step(PayloadWork::Poll, &f.bodies, &f.blocks, &Capture::default())
            .is_err()
    );
}

#[test]
fn local_retirement_cannot_mask_missing_committed_custody() {
    let f = Fixture::new();
    let mut worker = pending_stored_fetch(&f);
    f.bodies.prune_through(f.source.height()).unwrap();
    f.budget.set_limit_bytes(1 << 25);
    let progress = f.poll(&mut worker, PayloadWork::Poll);
    assert!(progress.retry && progress.events.is_empty() && progress.sends.is_empty());
    assert!(
        worker
            .step(PayloadWork::Poll, &f.bodies, &f.blocks, &Capture::default())
            .is_err()
    );
}

#[test]
fn local_retirement_cannot_mask_a_replaced_open_source() {
    let f = Fixture::new();
    let mut worker = pending_stored_fetch(&f);
    f.bodies.prune_through(f.source.height()).unwrap();
    let path = f
        .bodies
        .body_path(f.source.height(), &f.source.block_hash());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"replacement").unwrap();
    f.budget.set_limit_bytes(1 << 25);
    assert!(
        worker
            .step(PayloadWork::Poll, &f.bodies, &f.blocks, &Capture::default())
            .is_err()
    );
}

#[test]
fn both_stores_absent_is_the_only_remote_fetch_outcome() {
    let f = Fixture::new();
    let mut w = f.worker();
    let p = f.poll(
        &mut w,
        PayloadWork::Fetch {
            source: f.source.clone(),
            peers: vec![f.signers[1].public_key().clone()],
        },
    );
    let all = f.drain(&mut w, p);
    assert!(all.events.is_empty());
    assert!(
        matches!(all.sends.as_slice(),[(_,WireMessage::PayloadRequest(r))] if r.block_hash==f.source.block_hash())
    );
}
struct Corrupt;
impl BodyReader for Corrupt {
    fn begin_read(&self, _: AvailabilitySource) -> Result<Box<dyn BodyReadJob>, BodyReadError> {
        Err(BodyReadError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "corrupt disk",
        )))
    }
}
impl BodyStore for Corrupt {
    fn put(&self, _: &Hash32, _: &AvailableBody) -> io::Result<()> {
        unreachable!()
    }
    fn prune_through(&self, _: u64) -> io::Result<()> {
        unreachable!()
    }
}
#[test]
fn corruption_cannot_be_translated_into_absence_or_remote_fetch() {
    let f = Fixture::new();
    let mut w = f.worker();
    let result = w.step(
        PayloadWork::Fetch {
            source: f.source.clone(),
            peers: vec![f.signers[1].public_key().clone()],
        },
        &Corrupt,
        &f.blocks,
        &Capture::default(),
    );
    assert!(result.is_err());
}
#[test]
fn wrong_instance_never_enters_storage_or_acquisition() {
    let f = Fixture::new();
    let mut w = f.worker();
    let source = AvailabilitySource::new(
        Hash32([7; 32]),
        1,
        f.source.block_hash(),
        f.source.config().clone(),
    )
    .unwrap();
    assert!(
        w.step(
            PayloadWork::Fetch {
                source,
                peers: vec![]
            },
            &f.bodies,
            &f.blocks,
            &Capture::default(),
        )
        .is_err()
    );
}

#[test]
fn foreign_author_instance_is_rejected_before_any_signature() {
    use iroha_sumeragi::{
        crypto::SigningError,
        types::{PublicKey, Signature},
    };

    struct CountSigner {
        inner: Arc<dyn Signer>,
        calls: AtomicUsize,
    }
    impl Signer for CountSigner {
        fn public_key(&self) -> &PublicKey {
            self.inner.public_key()
        }
        fn sign(&self, preimage: &[u8]) -> Result<Signature, SigningError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.inner.sign(preimage)
        }
    }

    let mut f = Fixture::new();
    let signer = Arc::new(CountSigner {
        inner: f.signers[0].clone(),
        calls: AtomicUsize::new(0),
    });
    f.signers[0] = signer.clone();
    let mut w = f.worker();
    let request = |instance| {
        let mut header = f.body.header().clone();
        header.instance = instance;
        header.availability_digest = Hash32::ZERO;
        PayloadWork::Author {
            req: 19,
            config: f.source.config().clone(),
            header,
            payload: f.body.payload().clone(),
        }
    };
    let mut foreign = f.source.instance();
    foreign.0[0] ^= 1;
    let result = w.step(request(foreign), &f.bodies, &f.blocks, &Capture::default());
    assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::InvalidData));
    assert_eq!(
        signer.calls.load(Ordering::SeqCst),
        0,
        "a foreign author request reached the original signer"
    );

    let p = f.poll(&mut w, request(f.source.instance()));
    assert!(matches!(
        p.events.as_slice(),
        [Event::PayloadAuthored { req: 19, body }] if body == &f.body
    ));
    assert!(signer.calls.load(Ordering::SeqCst) > 1);
}

#[test]
fn author_hashes_only_the_header_with_the_final_availability_digest() {
    use iroha_sumeragi::{
        crypto::{AggregationError, Crypto},
        types::{AggregateSignature, PublicKey, Signature},
    };

    struct CountHashes {
        inner: Arc<BlsCrypto>,
        template: Hash32,
        signed: Hash32,
        template_calls: AtomicUsize,
        signed_calls: AtomicUsize,
    }
    impl Crypto for CountHashes {
        fn hash_chunks(&self, chunks: &[&[u8]]) -> Hash32 {
            let hash = self.inner.hash_chunks(chunks);
            if hash == self.template {
                self.template_calls.fetch_add(1, Ordering::SeqCst);
            }
            if hash == self.signed {
                self.signed_calls.fetch_add(1, Ordering::SeqCst);
            }
            hash
        }
        fn verify(&self, key: &PublicKey, msg: &[u8], sig: &Signature) -> bool {
            self.inner.verify(key, msg, sig)
        }
        fn aggregate(&self, sigs: &[Signature]) -> Result<AggregateSignature, AggregationError> {
            self.inner.aggregate(sigs)
        }
        fn verify_aggregate(
            &self,
            keys: &[&PublicKey],
            msg: &[u8],
            sig: &AggregateSignature,
        ) -> bool {
            self.inner.verify_aggregate(keys, msg, sig)
        }
        fn verify_aggregate_multi(
            &self,
            groups: &[(Vec<&PublicKey>, Vec<u8>)],
            sig: &AggregateSignature,
        ) -> bool {
            self.inner.verify_aggregate_multi(groups, sig)
        }
    }

    let f = Fixture::new();
    let mut header = f.body.header().clone();
    header.availability_digest = Hash32::ZERO;
    let crypto = Arc::new(CountHashes {
        inner: f.crypto.clone(),
        template: header.hash(&*f.crypto),
        signed: f.source.block_hash(),
        template_calls: AtomicUsize::new(0),
        signed_calls: AtomicUsize::new(0),
    });
    assert_ne!(crypto.template, crypto.signed);
    let mut w = PayloadWorker::new(
        f.source.instance(),
        f.budget.clone(),
        crypto.clone(),
        vec![f.signers[0].clone()],
        4,
        0,
    );
    let p = f.poll(
        &mut w,
        PayloadWork::Author {
            req: 19,
            config: f.source.config().clone(),
            header,
            payload: f.body.payload().clone(),
        },
    );
    assert!(matches!(
        p.events.as_slice(),
        [Event::PayloadAuthored { req: 19, body }] if body == &f.body
    ));
    assert!(crypto.signed_calls.load(Ordering::SeqCst) > 0);
    assert_eq!(crypto.template_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn pending_author_keeps_its_original_epoch_and_cancels_at_application() {
    let f = Fixture::new();
    let mut w = f.worker();
    let mut header = f.body.header().clone();
    header.availability_digest = Hash32::ZERO;
    let request = |req, config| PayloadWork::Author {
        req,
        config,
        header: header.clone(),
        payload: f.body.payload().clone(),
    };
    let hold = ChargedBuffer::<u8>::new((1 << 25) - f.budget.reserved_bytes(), &f.budget).unwrap();
    let p = f.poll(&mut w, request(19, f.source.config().clone()));
    assert!(p.retry && p.refused && p.events.is_empty());
    let mut outside = f.source.config().clone();
    outside.epoch.first_height = header.height + 1;
    let mut foreign = f.source.config().clone();
    foreign.epoch.id.context.0[0] ^= 1;
    for config in [outside, foreign] {
        let result = w.step(
            request(20, config),
            &f.bodies,
            &f.blocks,
            &Capture::default(),
        );
        assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::InvalidData));
        assert!(w.has_runnable(), "bad authority displaced the original job");
    }
    let p = f.poll(&mut w, PayloadWork::Applied(header.height - 1));
    assert!(p.retry && p.refused && p.events.is_empty());
    drop(hold);
    let p = f.poll(&mut w, PayloadWork::Applied(header.height));
    assert!(!p.retry && !p.refused && p.events.is_empty());
    assert!(!w.has_runnable());
}

#[test]
fn signing_refusal_retains_author_and_reports_local_fault_before_retry() {
    use iroha_sumeragi::{
        api::SigningKind,
        crypto::SigningError,
        types::{PublicKey, Signature},
    };
    struct RefusingSigner {
        inner: Arc<dyn Signer>,
        refused: Arc<AtomicBool>,
    }
    impl Signer for RefusingSigner {
        fn public_key(&self) -> &PublicKey {
            self.inner.public_key()
        }
        fn sign(&self, preimage: &[u8]) -> Result<Signature, SigningError> {
            if self.refused.load(Ordering::SeqCst) {
                return Err(SigningError::Refused);
            }
            self.inner.sign(preimage)
        }
    }
    let mut f = Fixture::new();
    let refused = Arc::new(AtomicBool::new(true));
    f.signers[0] = Arc::new(RefusingSigner {
        inner: f.signers[0].clone(),
        refused: refused.clone(),
    });
    let mut w = f.worker();
    let mut header = f.body.header().clone();
    header.availability_digest = Hash32::ZERO;
    let p = f.poll(
        &mut w,
        PayloadWork::Author {
            req: 19,
            config: f.source.config().clone(),
            header,
            payload: f.body.payload().clone(),
        },
    );
    assert!(p.retry && p.refused && p.sends.is_empty());
    assert!(matches!(
        p.events.as_slice(),
        [Event::SigningFailed {
            kind: SigningKind::PayloadManifest,
            error: SigningError::Refused,
            ..
        }]
    ));
    refused.store(false, Ordering::SeqCst);
    let p = f.poll(&mut w, PayloadWork::Poll);
    assert!(
        matches!(p.events.as_slice(), [Event::PayloadAuthored { req: 19, body }] if body == &f.body)
    );
}
